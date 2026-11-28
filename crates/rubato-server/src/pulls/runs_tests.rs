//! A pull request's workflow runs (issue #373, ADR 0091), against the fake: the shape, the
//! answer kept and when it is read again, the fallback to check runs, the budget, the deadline,
//! and 404 outside the map or the listing.

use super::runs::{FINISHED, RunsCache, UNFINISHED, pull_runs};
use super::tests::{H, REPO, calls, harness};
use super::view::PullPath;
use crate::auth::CurrentUser;
use crate::github_poll;
use crate::kernel::github::{JobInfo, RunInfo, StepInfo};
use crate::kernel::http::Ws;
use crate::kernel::tenancy::{TenantId, WsKey};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use rubato_protocol::ChecksStatus;
use rubato_protocol::pulls::{CheckRun, PullRuns, RunsSource, reason};
use serde_json::Value;
use std::collections::HashSet;
use std::time::Duration;

const HEAD: &str = "h5";

fn ws() -> WsKey {
    WsKey::of_default(rubato_protocol::DEFAULT_WORKSPACE)
}

/// Store the listing as the poll does, with the checks of the head as the fake has them.
async fn list(h: &H) {
    let map = h.app.map_of(&ws()).await.unwrap();
    let pass = github_poll::list_repo_pulls(
        &h.app,
        &TenantId::default_tenant(),
        &map.map,
        &mut github_poll::RepoView::default(),
        &HashSet::new(),
        true,
    )
    .await;
    assert_eq!(pass.failed, 0);
}

fn run_info(id: u64, name: &str, status: &str, conclusion: Option<&str>) -> RunInfo {
    RunInfo {
        id,
        name: name.into(),
        status: status.into(),
        conclusion: conclusion.map(str::to_owned),
        url: format!("https://github.com/{REPO}/actions/runs/{id}"),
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

/// A head with a failed run (`e2e`, failed at job `playwright`, step 2), a running one (`ci`,
/// job `test` on step 2 of 3) and a passed one (`lint`).
async fn seeded(checks: ChecksStatus) -> H {
    let h = harness().await;
    h.github.with(|g| {
        g.checks.insert(HEAD.into(), checks);
        g.workflow_runs.insert(
            HEAD.into(),
            vec![
                run_info(1, "lint", "completed", Some("success")),
                run_info(2, "ci", "in_progress", None),
                run_info(3, "e2e", "completed", Some("failure")),
            ],
        );
        g.run_jobs.insert(
            2,
            vec![JobInfo {
                name: "test".into(),
                status: "in_progress".into(),
                conclusion: None,
                url: "https://github.com/job/20".into(),
                steps: vec![
                    step(1, "completed", Some("success")),
                    step(2, "in_progress", None),
                    step(3, "queued", None),
                ],
            }],
        );
        g.run_jobs.insert(
            3,
            vec![JobInfo {
                name: "playwright".into(),
                status: "completed".into(),
                conclusion: Some("failure".into()),
                url: "https://github.com/job/30".into(),
                steps: vec![
                    step(1, "completed", Some("success")),
                    step(2, "completed", Some("failure")),
                ],
            }],
        );
    });
    list(&h).await;
    h
}

async fn runs(h: &H, repo: &str, number: u64) -> Result<PullRuns, (StatusCode, Value)> {
    let (owner, name) = repo.split_once('/').unwrap();
    pull_runs(
        State(h.app.clone()),
        Ws(ws()),
        CurrentUser("m0x6A".into()),
        Path(PullPath {
            owner: owner.into(),
            repo: name.into(),
            number,
        }),
    )
    .await
    .map(|Json(d)| d)
    .map_err(|(s, Json(v))| (s, v))
}

fn cache(h: &H) -> std::sync::Arc<RunsCache> {
    h.app.slots.get::<RunsCache>()
}

#[tokio::test]
async fn a_failed_run_names_its_job_and_step_and_a_running_one_the_step_it_is_on() {
    let h = seeded(ChecksStatus::Red).await;
    let r = runs(&h, REPO, 5).await.unwrap();
    assert_eq!(
        (r.source, r.head_sha.as_str(), r.cut),
        (RunsSource::Actions, HEAD, false)
    );
    let names: Vec<&str> = r.runs.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(
        names,
        ["e2e", "ci", "lint"],
        "failed, then unfinished, then the rest"
    );
    let failed = r.runs[0].at.as_ref().unwrap();
    assert_eq!(
        (
            failed.job.as_str(),
            failed.step.as_deref(),
            failed.step_number,
            failed.steps_total
        ),
        ("playwright", Some("step 2"), Some(2), Some(2))
    );
    assert_eq!(failed.url, "https://github.com/job/30");
    let running = r.runs[1].at.as_ref().unwrap();
    assert_eq!(
        (
            running.job.as_str(),
            running.step.as_deref(),
            running.step_number,
            running.steps_total
        ),
        ("test", Some("step 2"), Some(2), Some(3))
    );
    assert!(r.runs[2].at.is_none());
    // One call for the runs, one per run that is not a finished success; none for the passed.
    assert_eq!((calls(&h, "workflow_runs"), calls(&h, "run_jobs")), (1, 2));
}

#[tokio::test]
async fn an_answer_is_reused_until_its_time_is_up() {
    let h = seeded(ChecksStatus::Red).await;
    runs(&h, REPO, 5).await.unwrap();
    // Spelled another way, the same pull request and the same answer.
    runs(&h, "M0X6A/Rubato", 5).await.unwrap();
    assert_eq!(
        calls(&h, "workflow_runs"),
        1,
        "the second read is from memory"
    );
    // A run is unfinished: the answer lasts 20 s, not 300.
    cache(&h).age(UNFINISHED - Duration::from_secs(1));
    runs(&h, REPO, 5).await.unwrap();
    assert_eq!(calls(&h, "workflow_runs"), 1);
    cache(&h).age(Duration::from_secs(2));
    runs(&h, REPO, 5).await.unwrap();
    assert_eq!(calls(&h, "workflow_runs"), 2);
}

#[tokio::test]
async fn finished_runs_are_kept_longer() {
    let h = seeded(ChecksStatus::Red).await;
    h.github.with(|g| {
        g.workflow_runs.insert(
            HEAD.into(),
            vec![run_info(3, "e2e", "completed", Some("failure"))],
        );
    });
    runs(&h, REPO, 5).await.unwrap();
    cache(&h).age(FINISHED - Duration::from_secs(5));
    runs(&h, REPO, 5).await.unwrap();
    assert_eq!(calls(&h, "workflow_runs"), 1);
    cache(&h).age(Duration::from_secs(10));
    runs(&h, REPO, 5).await.unwrap();
    assert_eq!(calls(&h, "workflow_runs"), 2);
}

#[tokio::test]
async fn two_requests_at_once_make_one_read() {
    let h = seeded(ChecksStatus::Red).await;
    h.github
        .with(|g| g.runs_delay = Some(Duration::from_millis(50)));
    let (a, b) = tokio::join!(runs(&h, REPO, 5), runs(&h, REPO, 5));
    assert!(a.is_ok() && b.is_ok());
    assert_eq!(calls(&h, "workflow_runs"), 1);
}

/// Without the token in the cache entry the second read here is answered from memory, and a
/// run again at the same head keeps showing the old failure.
#[tokio::test]
async fn folded_checks_that_changed_at_the_same_head_read_again() {
    let h = seeded(ChecksStatus::Pending).await;
    runs(&h, REPO, 5).await.unwrap();
    assert_eq!(calls(&h, "workflow_runs"), 1);
    // The poll reads the checks again (pending is due) and now finds them green.
    h.github.with(|g| {
        g.checks.insert(HEAD.into(), ChecksStatus::Green);
    });
    list(&h).await;
    runs(&h, REPO, 5).await.unwrap();
    assert_eq!(
        calls(&h, "workflow_runs"),
        2,
        "inside the 20 s, and read again"
    );
}

#[tokio::test]
async fn a_moved_head_reads_again_at_the_new_head() {
    let h = seeded(ChecksStatus::Red).await;
    runs(&h, REPO, 5).await.unwrap();
    h.github.with(|g| {
        for p in g.pulls.values_mut() {
            p.head_sha = "h6".into();
        }
        g.workflow_runs
            .insert("h6".into(), vec![run_info(9, "ci", "queued", None)]);
    });
    list(&h).await;
    let r = runs(&h, REPO, 5).await.unwrap();
    assert_eq!(r.head_sha, "h6");
    assert_eq!(r.runs.len(), 1);
    assert_eq!(calls(&h, "workflow_runs"), 2);
}

#[tokio::test]
async fn without_the_actions_permission_the_answer_is_the_check_runs() {
    let h = seeded(ChecksStatus::Red).await;
    h.github.with(|g| {
        g.runs_not_permitted = true;
        g.check_runs.insert(
            HEAD.into(),
            vec![
                CheckRun {
                    name: "lint".into(),
                    status: "completed".into(),
                    conclusion: Some("success".into()),
                    url: "https://github.com/run/1".into(),
                },
                CheckRun {
                    name: "playwright".into(),
                    status: "completed".into(),
                    conclusion: Some("failure".into()),
                    url: "https://github.com/run/2".into(),
                },
            ],
        );
    });
    let r = runs(&h, REPO, 5).await.unwrap();
    assert_eq!(r.source, RunsSource::Checks);
    let names: Vec<&str> = r.runs.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(names, ["playwright", "lint"]);
    assert!(r.runs.iter().all(|w| w.at.is_none()));
    assert_eq!((calls(&h, "check_runs"), calls(&h, "run_jobs")), (1, 0));
}

/// A rate limit answers 403 too. It is a failure: no second call, and not "lacks the permission".
#[tokio::test]
async fn a_rate_limit_is_a_failure_and_makes_no_second_call() {
    let h = seeded(ChecksStatus::Red).await;
    h.github
        .with(|g| g.runs_error = Some("403 API rate limit exceeded".into()));
    let (s, v) = runs(&h, REPO, 5).await.unwrap_err();
    assert_eq!(
        (s, v["reason"].as_str()),
        (StatusCode::BAD_GATEWAY, Some(reason::GITHUB_FAILED))
    );
    assert_eq!((calls(&h, "check_runs"), calls(&h, "run_jobs")), (0, 0));
    // Nothing was kept: the next request reads.
    h.github.with(|g| g.runs_error = None);
    assert!(runs(&h, REPO, 5).await.is_ok());
}

#[tokio::test]
async fn a_github_that_hangs_ends_as_a_failure_at_the_deadline() {
    let h = seeded(ChecksStatus::Red).await;
    cache(&h).set_deadline(Duration::from_millis(30));
    h.github
        .with(|g| g.runs_delay = Some(Duration::from_secs(5)));
    let started = std::time::Instant::now();
    let (s, v) = runs(&h, REPO, 5).await.unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(
        (s, v["reason"].as_str()),
        (StatusCode::BAD_GATEWAY, Some(reason::GITHUB_FAILED))
    );
}

#[tokio::test]
async fn a_spent_budget_serves_the_last_answer_and_calls_nothing() {
    let h = seeded(ChecksStatus::Red).await;
    let first = runs(&h, REPO, 5).await.unwrap();
    let before = h.github.calls().len();
    cache(&h).drain(TenantId::default_tenant().as_str());
    cache(&h).age(FINISHED * 2);
    let again = runs(&h, REPO, 5).await.unwrap();
    assert_eq!(
        again.read_at, first.read_at,
        "the last answer, with its own age"
    );
    assert_eq!(
        h.github.calls().len(),
        before,
        "no call while the budget is spent"
    );
}

#[tokio::test]
async fn a_spent_budget_with_no_earlier_answer_says_throttled() {
    let h = seeded(ChecksStatus::Red).await;
    cache(&h).drain(TenantId::default_tenant().as_str());
    let (s, v) = runs(&h, REPO, 5).await.unwrap_err();
    assert_eq!(
        (s, v["reason"].as_str()),
        (StatusCode::TOO_MANY_REQUESTS, Some(reason::THROTTLED))
    );
    assert_eq!(calls(&h, "workflow_runs"), 0);
}

#[tokio::test]
async fn more_runs_than_are_read_make_the_answer_cut() {
    let h = seeded(ChecksStatus::Red).await;
    h.github.with(|g| {
        g.workflow_runs.insert(
            HEAD.into(),
            (1..=5)
                .map(|i| run_info(i, &format!("w{i}"), "completed", Some("failure")))
                .collect(),
        );
    });
    let r = runs(&h, REPO, 5).await.unwrap();
    assert!(r.cut);
    assert_eq!(
        calls(&h, "run_jobs"),
        rubato_protocol::pulls::RUNS_WITH_JOBS
    );
    assert_eq!(
        r.runs.len(),
        5,
        "every run is listed; three have their jobs read"
    );
}

#[tokio::test]
async fn a_repo_outside_the_map_and_a_pull_request_not_listed_are_not_found() {
    let h = seeded(ChecksStatus::Red).await;
    let (s, v) = runs(&h, "m0x6A/elsewhere", 5).await.unwrap_err();
    assert_eq!(
        (s, v["reason"].as_str()),
        (StatusCode::NOT_FOUND, Some(reason::UNKNOWN_REPO))
    );
    let (s, v) = runs(&h, REPO, 99).await.unwrap_err();
    assert_eq!(
        (s, v["reason"].as_str()),
        (StatusCode::NOT_FOUND, Some(reason::NO_PULL))
    );
    assert_eq!(calls(&h, "workflow_runs"), 0, "nothing read for either");
}

/// ADR 0091: nothing about runs is read on the poll tick.
#[tokio::test]
async fn the_poll_reads_no_runs() {
    let h = seeded(ChecksStatus::Red).await;
    list(&h).await;
    assert_eq!((calls(&h, "workflow_runs"), calls(&h, "run_jobs")), (0, 0));
}
