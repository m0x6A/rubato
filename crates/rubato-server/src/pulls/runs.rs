//! `GET /api/pulls/{owner}/{repo}/{number}/runs` (map-scoped): the workflow runs at an open pull
//! request's head, with the job and step each failed at or is on (issue #373, ADR 0091). Read
//! from GitHub only when someone asks, kept in memory in a cache of its own (the view's
//! `cache.rs` has one fixed lifetime and no head in its key), under a budget per tenant.
//! Facts shown beside an issue; nothing here reaches progress.

use super::view::{PullPath, known_repo};
use crate::auth::CurrentUser;
use crate::github_poll;
use crate::kernel::github::{JobInfo, RunInfo, RunsError, excerpt_name};
use crate::kernel::http::Ws;
use crate::kernel::state::App;
use crate::kernel::tenancy::TenantId;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use chrono::Utc;
use rubato_protocol::ChecksStatus;
use rubato_protocol::otel::{attr, metric};
use rubato_protocol::pulls::{
    PullRuns, RUNS_CALLS_PER_MINUTE, RUNS_WITH_JOBS, RunPoint, RunsSource, WorkflowRun, reason,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Refused = (StatusCode, Json<Value>);

/// How long an answer with an unfinished run is reused.
pub const UNFINISHED: Duration = Duration::from_secs(20);
/// The same while the tenant's budget is spent or its rate limit is under half.
pub const UNFINISHED_SLOW: Duration = Duration::from_secs(60);
/// How long an answer whose runs are all finished is reused.
pub const FINISHED: Duration = Duration::from_secs(300);
/// One read, all its calls together, ends by this (the request timeout is 30 s, ADR 0090).
pub const DEADLINE: Duration = Duration::from_secs(20);

fn count(outcome: &'static str) {
    use opentelemetry::KeyValue;
    use std::sync::OnceLock;
    static C: OnceLock<opentelemetry::metrics::Counter<u64>> = OnceLock::new();
    C.get_or_init(|| {
        opentelemetry::global::meter("rubato-server")
            .u64_counter(metric::PULLS_RUNS_FETCHES)
            .build()
    })
    .add(1, &[KeyValue::new(attr::OUTCOME, outcome)]);
}

fn ok(conclusion: Option<&str>) -> bool {
    matches!(conclusion, Some("success" | "neutral" | "skipped"))
}

/// One run with the place to look in it. `jobs` is absent when they were not read: the run
/// passed, or more runs needed their jobs than are read.
///
/// - A failed run points at its first failed job and that job's first failed step, and counts
///   its other failed jobs.
/// - An unfinished run points at its first job in progress and that job's step in progress;
///   when no job runs yet, at its first job that is not finished, with no step.
pub fn fold_run(run: &RunInfo, jobs: Option<&[JobInfo]>) -> WorkflowRun {
    let finished = run.status == "completed";
    let bad = |j: &&JobInfo| j.status == "completed" && !ok(j.conclusion.as_deref());
    let point = |j: &JobInfo, step: Option<&crate::kernel::github::StepInfo>, more: u32| RunPoint {
        job: excerpt_name(&j.name),
        step: step.map(|s| excerpt_name(&s.name)),
        step_number: step.map(|s| s.number),
        steps_total: (!j.steps.is_empty()).then_some(j.steps.len() as u32),
        more_failed: more,
        url: j.url.clone(),
    };
    let at = jobs.and_then(|jobs| {
        if finished {
            if ok(run.conclusion.as_deref()) {
                return None;
            }
            let failed: Vec<&JobInfo> = jobs.iter().filter(bad).collect();
            let first = failed.first()?;
            let step = first
                .steps
                .iter()
                .find(|s| s.status == "completed" && !ok(s.conclusion.as_deref()));
            Some(point(first, step, failed.len() as u32 - 1))
        } else {
            let failed = jobs.iter().filter(bad).count() as u32;
            match jobs.iter().find(|j| j.status == "in_progress") {
                Some(j) => Some(point(
                    j,
                    j.steps.iter().find(|s| s.status == "in_progress"),
                    failed,
                )),
                None => jobs
                    .iter()
                    .find(|j| j.status != "completed")
                    .map(|j| point(j, None, failed)),
            }
        }
    });
    WorkflowRun {
        name: excerpt_name(&run.name),
        status: run.status.clone(),
        conclusion: run.conclusion.clone(),
        url: run.url.clone(),
        attempt: run.attempt.max(1),
        at,
    }
}

/// Failed first, then unfinished, then the rest; by name inside each.
fn rank(r: &WorkflowRun) -> u8 {
    if r.failed() {
        0
    } else if r.unfinished() {
        1
    } else {
        2
    }
}

fn sorted(mut runs: Vec<WorkflowRun>) -> Vec<WorkflowRun> {
    runs.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name)));
    runs
}

/// What an answer was read at: when the stored listing says otherwise, it is stale at once. A
/// run again at the same head turns the folded checks to pending, which is what catches it.
type Token = (String, Option<ChecksStatus>);
type Key = (String, String, u64);

struct Entry {
    at: Instant,
    life: Duration,
    token: Token,
    value: Arc<PullRuns>,
}

struct Bucket {
    tokens: f64,
    at: Instant,
}

/// Answers per (tenant, repo, number), one read in flight per key, and each tenant's budget.
#[derive(Default)]
pub struct RunsCache {
    entries: Mutex<HashMap<Key, Entry>>,
    flights: Mutex<HashMap<Key, Arc<tokio::sync::Mutex<()>>>>,
    buckets: Mutex<HashMap<String, Bucket>>,
    /// Tests shorten the deadline; zero means [`DEADLINE`].
    deadline_ms: std::sync::atomic::AtomicU64,
}

impl RunsCache {
    fn fresh(&self, key: &Key, token: &Token) -> Option<Arc<PullRuns>> {
        let m = self.entries.lock().unwrap();
        m.get(key)
            .filter(|e| &e.token == token && e.at.elapsed() < e.life)
            .map(|e| e.value.clone())
    }

    fn last(&self, key: &Key) -> Option<Arc<PullRuns>> {
        self.entries
            .lock()
            .unwrap()
            .get(key)
            .map(|e| e.value.clone())
    }

    fn keep(&self, key: Key, token: Token, life: Duration, value: Arc<PullRuns>) {
        let mut m = self.entries.lock().unwrap();
        // Closed pull requests are never asked for again: drop what has long expired.
        m.retain(|_, e| e.at.elapsed() < FINISHED * 4);
        m.insert(
            key,
            Entry {
                at: Instant::now(),
                life,
                token,
                value,
            },
        );
    }

    fn flight(&self, key: &Key) -> Arc<tokio::sync::Mutex<()>> {
        let mut m = self.flights.lock().unwrap();
        m.retain(|_, f| Arc::strong_count(f) > 1);
        m.entry(key.clone()).or_default().clone()
    }

    /// Take up to `want` calls from the tenant's budget; how many it gave.
    fn take(&self, tenant: &str, want: u32) -> u32 {
        let cap = f64::from(RUNS_CALLS_PER_MINUTE);
        let mut m = self.buckets.lock().unwrap();
        let b = m.entry(tenant.to_owned()).or_insert(Bucket {
            tokens: cap,
            at: Instant::now(),
        });
        b.tokens = (b.tokens + b.at.elapsed().as_secs_f64() * cap / 60.0).min(cap);
        b.at = Instant::now();
        let given = (b.tokens.floor() as u32).min(want);
        b.tokens -= f64::from(given);
        given
    }

    /// Whether the tenant's budget has no call left right now.
    fn spent(&self, tenant: &str) -> bool {
        let given = self.take(tenant, 1);
        if let Some(b) = self.buckets.lock().unwrap().get_mut(tenant) {
            b.tokens += f64::from(given);
        }
        given == 0
    }

    fn deadline(&self) -> Duration {
        match self.deadline_ms.load(std::sync::atomic::Ordering::Relaxed) {
            0 => DEADLINE,
            ms => Duration::from_millis(ms),
        }
    }

    #[cfg(test)]
    pub(super) fn set_deadline(&self, d: Duration) {
        self.deadline_ms
            .store(d.as_millis() as u64, std::sync::atomic::Ordering::Relaxed);
    }

    /// Make every kept answer `by` older, as if that long had passed.
    #[cfg(test)]
    pub(super) fn age(&self, by: Duration) {
        for e in self.entries.lock().unwrap().values_mut() {
            e.at = e.at.checked_sub(by).expect("a clock that old");
        }
    }

    #[cfg(test)]
    pub(super) fn drain(&self, tenant: &str) {
        self.take(tenant, RUNS_CALLS_PER_MINUTE);
    }
}

/// The pull request's head and folded checks as the poll last stored them: the listing for the
/// head, `pull_requests` for a tracked issue's checks (ADR 0023), as the overview joins them.
async fn stored(app: &App, t: &TenantId, repo: &str, number: u64) -> anyhow::Result<Option<Token>> {
    let listed = github_poll::repo_pulls(&app.db, t).await?;
    let Some(pull) = listed
        .iter()
        .filter(|r| r.repo.eq_ignore_ascii_case(repo))
        .flat_map(|r| &r.pulls)
        .find(|p| p.number == number)
    else {
        return Ok(None);
    };
    let tracked = github_poll::all_prs(&app.db, t)
        .await?
        .into_values()
        .find(|p| p.repo.eq_ignore_ascii_case(repo) && p.number == number)
        .map(|p| p.checks);
    Ok(Some((pull.head_sha.clone(), tracked.or(pull.checks))))
}

enum Read {
    Actions(PullRuns),
    Fallback(PullRuns),
}

/// Read the runs at `sha` and the jobs of those that need them, as far as the tenant's budget
/// reaches; a run whose jobs it does not reach makes the answer `cut`.
async fn read(
    app: &App,
    t: &TenantId,
    repo: &str,
    number: u64,
    sha: &str,
    cache: &RunsCache,
) -> anyhow::Result<Read> {
    let github = app.github.within(t, repo);
    let answer = |source, runs: Vec<WorkflowRun>, cut| PullRuns {
        repo: repo.to_owned(),
        number,
        head_sha: sha.to_owned(),
        source,
        runs: sorted(runs),
        cut,
        read_at: Utc::now(),
    };
    let page = match github.workflow_runs(repo, sha).await {
        Ok(p) => p,
        Err(RunsError::NotPermitted) => {
            // One more call, taken from the budget when it has one; never refused for it.
            cache.take(t.as_str(), 1);
            let checks = github.check_runs(repo, sha).await?;
            let runs = checks
                .into_iter()
                .map(|c| WorkflowRun {
                    name: excerpt_name(&c.name),
                    status: c.status,
                    conclusion: c.conclusion,
                    url: c.url,
                    attempt: 1,
                    at: None,
                })
                .collect();
            return Ok(Read::Fallback(answer(RunsSource::Checks, runs, false)));
        }
        Err(RunsError::Other(e)) => return Err(e),
    };
    let mut cut = page.full;
    // Failed runs first: when not all can have their jobs read, those are the ones to name.
    let mut wanted: Vec<&RunInfo> = page
        .items
        .iter()
        .filter(|r| r.status != "completed" || !ok(r.conclusion.as_deref()))
        .collect();
    wanted.sort_by_key(|r| r.status != "completed");
    let granted = cache.take(t.as_str(), wanted.len().min(RUNS_WITH_JOBS) as u32) as usize;
    if wanted.len() > granted {
        cut = true;
        wanted.truncate(granted);
    }
    let jobs = futures_util::future::join_all(
        wanted
            .iter()
            .map(|r| async { (r.id, github.run_jobs(repo, r.id).await) }),
    )
    .await;
    let mut by_run: HashMap<u64, Vec<JobInfo>> = HashMap::new();
    for (id, result) in jobs {
        match result {
            Ok(p) => {
                cut |= p.full;
                by_run.insert(id, p.items);
            }
            Err(RunsError::NotPermitted) => {
                anyhow::bail!("jobs of run {id} are not readable though its run is")
            }
            Err(RunsError::Other(e)) => return Err(e),
        }
    }
    let runs = page
        .items
        .iter()
        .map(|r| fold_run(r, by_run.get(&r.id).map(Vec::as_slice)))
        .collect();
    Ok(Read::Actions(answer(RunsSource::Actions, runs, cut)))
}

pub async fn pull_runs(
    State(app): State<App>,
    ws: Ws,
    CurrentUser(_login): CurrentUser,
    Path(p): Path<PullPath>,
) -> Result<Json<PullRuns>, Refused> {
    let fail = |status: StatusCode, why: &str| (status, Json(json!({ "reason": why })));
    let asked = format!("{}/{}", p.owner, p.repo);
    let t = ws.key().tenant().clone();
    let Some(map) = app.map_of(ws.key()).await else {
        return Err(fail(StatusCode::SERVICE_UNAVAILABLE, "no_map"));
    };
    let failed = |e: anyhow::Error| {
        count("failed");
        tracing::warn!(rubato.tenant = %t, rubato.repo = %asked, rubato.pr = p.number, error = %format!("{e:#}"), "pull runs failed");
        fail(StatusCode::BAD_GATEWAY, reason::GITHUB_FAILED)
    };
    let repo = match known_repo(&app, &t, &map, &asked).await {
        Ok(Some(r)) => r,
        Ok(None) => return Err(fail(StatusCode::NOT_FOUND, reason::UNKNOWN_REPO)),
        Err(e) => return Err(failed(e)),
    };
    let token = match stored(&app, &t, &repo, p.number).await {
        Ok(Some(token)) => token,
        Ok(None) => {
            count("no_pull");
            return Err(fail(StatusCode::NOT_FOUND, reason::NO_PULL));
        }
        Err(e) => return Err(failed(e)),
    };
    let cache = app.slots.get::<RunsCache>();
    let key: Key = (t.to_string(), repo.to_ascii_lowercase(), p.number);
    if let Some(v) = cache.fresh(&key, &token) {
        count("cached");
        return Ok(Json((*v).clone()));
    }
    let flight = cache.flight(&key);
    let _one = flight.lock().await;
    // Whoever held the flight may have read what this request waits for.
    if let Some(v) = cache.fresh(&key, &token) {
        count("cached");
        return Ok(Json((*v).clone()));
    }
    if cache.take(t.as_str(), 1) == 0 {
        count("throttled");
        return match cache.last(&key) {
            Some(v) => Ok(Json((*v).clone())),
            None => Err(fail(StatusCode::TOO_MANY_REQUESTS, reason::THROTTLED)),
        };
    }
    let reading = read(&app, &t, &repo, p.number, &token.0, &cache);
    let (value, outcome) = match tokio::time::timeout(cache.deadline(), reading).await {
        Ok(Ok(Read::Actions(v))) => (v, "fetched"),
        Ok(Ok(Read::Fallback(v))) => (v, "fallback"),
        Ok(Err(e)) => return Err(failed(e)),
        Err(_) => {
            return Err(failed(anyhow::anyhow!(
                "no answer within {} s",
                cache.deadline().as_secs()
            )));
        }
    };
    let slow = cache.spent(t.as_str()) || github_poll::rate_limit_low(&app, &t);
    let life = if !value.runs.iter().any(WorkflowRun::unfinished) {
        FINISHED
    } else if slow {
        UNFINISHED_SLOW
    } else {
        UNFINISHED
    };
    let value = Arc::new(value);
    cache.keep(key, token, life, value.clone());
    count(outcome);
    Ok(Json((*value).clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::github::StepInfo;

    fn run(status: &str, conclusion: Option<&str>) -> RunInfo {
        RunInfo {
            id: 1,
            name: "ci".into(),
            status: status.into(),
            conclusion: conclusion.map(str::to_owned),
            url: "https://github.com/o/r/actions/runs/1".into(),
            attempt: 1,
        }
    }

    fn step(n: u32, status: &str, conclusion: Option<&str>) -> StepInfo {
        StepInfo {
            name: format!("step {n}"),
            status: status.into(),
            conclusion: conclusion.map(str::to_owned),
            number: n,
        }
    }

    fn job(name: &str, status: &str, conclusion: Option<&str>, steps: Vec<StepInfo>) -> JobInfo {
        JobInfo {
            name: name.into(),
            status: status.into(),
            conclusion: conclusion.map(str::to_owned),
            url: format!("https://github.com/o/r/actions/runs/1/job/{name}"),
            steps,
        }
    }

    /// (job, step, step number, steps total, more failed), or none.
    type Want = Option<(
        &'static str,
        Option<&'static str>,
        Option<u32>,
        Option<u32>,
        u32,
    )>;

    fn cases() -> Vec<(&'static str, RunInfo, Option<Vec<JobInfo>>, Want)> {
        let done = |n| step(n, "completed", Some("success"));
        vec![
            (
                "a passed run points nowhere, even with its jobs",
                run("completed", Some("success")),
                Some(vec![job(
                    "build",
                    "completed",
                    Some("success"),
                    vec![done(1)],
                )]),
                None,
            ),
            (
                "a failed run whose jobs were not read points nowhere",
                run("completed", Some("failure")),
                None,
                None,
            ),
            (
                "a failed run points at its first failed job and step",
                run("completed", Some("failure")),
                Some(vec![
                    job("build", "completed", Some("success"), vec![done(1)]),
                    job(
                        "test",
                        "completed",
                        Some("failure"),
                        vec![
                            done(1),
                            step(2, "completed", Some("failure")),
                            step(3, "completed", Some("skipped")),
                        ],
                    ),
                ]),
                Some(("test", Some("step 2"), Some(2), Some(3), 0)),
            ),
            (
                "other failed jobs are counted",
                run("completed", Some("failure")),
                Some(vec![
                    job(
                        "a",
                        "completed",
                        Some("failure"),
                        vec![step(1, "completed", Some("failure"))],
                    ),
                    job("b", "completed", Some("timed_out"), vec![]),
                    job("c", "completed", Some("cancelled"), vec![]),
                ]),
                Some(("a", Some("step 1"), Some(1), Some(1), 2)),
            ),
            (
                "a timed out job with no failed step names only the job",
                run("completed", Some("timed_out")),
                Some(vec![job(
                    "slow",
                    "completed",
                    Some("timed_out"),
                    vec![done(1)],
                )]),
                Some(("slow", None, None, Some(1), 0)),
            ),
            (
                "a running run points at the job and step in progress",
                run("in_progress", None),
                Some(vec![
                    job("build", "completed", Some("success"), vec![done(1)]),
                    job(
                        "test",
                        "in_progress",
                        None,
                        vec![
                            done(1),
                            done(2),
                            done(3),
                            step(4, "in_progress", None),
                            step(5, "queued", None),
                        ],
                    ),
                ]),
                Some(("test", Some("step 4"), Some(4), Some(5), 0)),
            ),
            (
                "a running run counts the jobs that already failed",
                run("in_progress", None),
                Some(vec![
                    job("lint", "completed", Some("failure"), vec![]),
                    job(
                        "test",
                        "in_progress",
                        None,
                        vec![step(1, "in_progress", None)],
                    ),
                ]),
                Some(("test", Some("step 1"), Some(1), Some(1), 1)),
            ),
            (
                "a job whose steps are not listed yet names only the job",
                run("in_progress", None),
                Some(vec![job("test", "in_progress", None, vec![])]),
                Some(("test", None, None, None, 0)),
            ),
            (
                "a queued run points at its first waiting job, with no step",
                run("queued", None),
                Some(vec![job("build", "queued", None, vec![])]),
                Some(("build", None, None, None, 0)),
            ),
        ]
    }

    fn mismatches(cases: &[(&'static str, RunInfo, Option<Vec<JobInfo>>, Want)]) -> Vec<String> {
        cases
            .iter()
            .filter_map(|(name, run, jobs, want)| {
                let got = fold_run(run, jobs.as_deref())
                    .at
                    .map(|p| (p.job, p.step, p.step_number, p.steps_total, p.more_failed));
                let want =
                    want.map(|(j, s, n, t, m)| (j.to_owned(), s.map(str::to_owned), n, t, m));
                (got != want).then(|| format!("{name}: got {got:?}, want {want:?}"))
            })
            .collect()
    }

    #[test]
    fn a_run_folds_to_the_place_to_look() {
        let cases = cases();
        let wrong = mismatches(&cases);
        println!("checked {} fold_run cases", cases.len());
        assert!(cases.len() >= 9);
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// must fail: a run folded to the wrong job is reported, so the table can fail.
    #[test]
    fn a_run_folded_to_the_wrong_job_is_reported() {
        let mut cases = cases();
        cases[2].3 = Some(("build", Some("step 2"), Some(2), Some(3), 0));
        let wrong = mismatches(&cases);
        assert_eq!(wrong.len(), 1, "{wrong:#?}");
        assert!(wrong[0].starts_with("a failed run points at its first failed job and step"));
    }

    #[test]
    fn runs_are_ordered_failed_then_unfinished_then_the_rest() {
        let named = |name: &str, status: &str, conclusion: Option<&str>| {
            let mut r = run(status, conclusion);
            r.name = name.into();
            fold_run(&r, None)
        };
        let order: Vec<String> = sorted(vec![
            named("z-green", "completed", Some("success")),
            named("b-running", "in_progress", None),
            named("y-red", "completed", Some("failure")),
            named("a-green", "completed", Some("skipped")),
            named("c-red", "completed", Some("cancelled")),
        ])
        .into_iter()
        .map(|r| r.name)
        .collect();
        assert_eq!(order, ["c-red", "y-red", "b-running", "a-green", "z-green"]);
    }

    #[test]
    fn a_long_name_is_cut() {
        let mut r = run("completed", Some("success"));
        r.name = "é".repeat(200);
        let folded = fold_run(&r, None);
        assert!(folded.name.len() <= rubato_protocol::pulls::RUN_NAME_MAX);
    }

    #[test]
    fn the_budget_gives_what_it_has_and_no_more() {
        let c = RunsCache::default();
        assert_eq!(c.take("t", 4), 4);
        assert_eq!(
            c.take("t", RUNS_CALLS_PER_MINUTE),
            RUNS_CALLS_PER_MINUTE - 4
        );
        assert_eq!(c.take("t", 1), 0);
        // Another tenant has its own.
        assert_eq!(c.take("u", 1), 1);
        assert!(c.spent("t"));
        assert!(!c.spent("u"));
        assert_eq!(
            c.take("u", RUNS_CALLS_PER_MINUTE),
            RUNS_CALLS_PER_MINUTE - 1
        );
    }
}
