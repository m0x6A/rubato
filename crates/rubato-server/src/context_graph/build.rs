//! Building sources (ADR 0084). A repository source: one call for the default-branch head, and
//! only when the head or the generator moved, the tarball, the extraction and a whole-source
//! replace. Repositories are built one at a time across the server, so a burst is one tarball
//! and one parse.

use super::extract::{Extracted, Extractor};
use super::metrics;
use super::{team, workspace};
use crate::kernel::github::Tarball;
use crate::kernel::state::App;
use anyhow::{Context, Result};
use rubato_graph::{Build, Replaced, Store};
use rubato_protocol::graph::{GraphEdge, GraphNode, kind, source_key};
use rubato_protocol::limits;
use rubato_protocol::otel::span;
use std::collections::BTreeSet;
use std::io::Read;
use std::time::Duration;
use tracing::Instrument;

/// The extraction's version. A bump rebuilds every repository source once, at its next tick.
pub const GENERATOR: u32 = 2;

/// The whole of one tarball download. The next tick is the retry.
const TARBALL_DEADLINE: Duration = Duration::from_secs(120);

/// What one build of one source came to (`rubato.outcome` on `rubato.graph.build`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The source's rows are new.
    Built,
    /// The stored rows are still what the repository or the tables say.
    Unchanged,
    /// The build failed for this reason; the previous rows stay.
    Failed(&'static str),
    /// A newer build or a removal overtook this one; it wrote nothing.
    Lost,
}

impl Outcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            Outcome::Built => "built",
            Outcome::Unchanged => "unchanged",
            Outcome::Failed(_) => "failed",
            Outcome::Lost => "lost",
        }
    }
    pub fn reason(&self) -> &'static str {
        match self {
            Outcome::Failed(r) => r,
            _ => "",
        }
    }
}

/// What one tick did, for its tests and its log line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tick {
    pub built: Vec<String>,
    pub unchanged: Vec<String>,
    pub failed: Vec<(String, &'static str)>,
    pub removed: Vec<String>,
    /// The workspaces whose maps the tick saw.
    pub maps: BTreeSet<crate::kernel::tenancy::WsKey>,
}

impl Tick {
    /// Whether what the overview shows changed.
    fn changed(&self) -> bool {
        !(self.built.is_empty() && self.failed.is_empty() && self.removed.is_empty())
    }
}

/// Read a tarball as GitHub serves it (gzip, one top-level directory) as a stream, entry by
/// entry: the repository is never whole in memory. Stops at the caps and says which one.
pub(super) fn read_tarball(gz: &[u8], repo: &str) -> Result<Extracted> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(gz));
    let mut extractor = Extractor::new(repo);
    let mut read: u64 = 0;
    let mut buf = Vec::new();
    for entry in archive.entries().context("reading the tarball")? {
        let mut entry = entry.context("reading a tarball entry")?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let size = entry.size();
        read += size;
        if read > limits::GRAPH_TARBALL_READ_MAX_BYTES {
            extractor.cut("tarball_read");
            break;
        }
        let path = entry.path().context("a tarball path")?;
        // Drop the top-level directory GitHub adds (`<owner>-<repo>-<sha>/`).
        let Some(path) = path
            .to_str()
            .and_then(|p| p.split_once('/'))
            .map(|(_, rest)| rest.to_owned())
            .filter(|p| !p.is_empty())
        else {
            continue;
        };
        if size as usize <= limits::GRAPH_PARSE_FILE_MAX_BYTES {
            buf.clear();
            entry
                .read_to_end(&mut buf)
                .with_context(|| format!("reading {path}"))?;
            extractor.file(&path, size, Some(&buf));
        } else {
            extractor.file(&path, size, None);
        }
        if extractor.is_full() {
            break;
        }
    }
    Ok(extractor.finish())
}

/// Build one repository's source if its head or the generator moved.
pub(super) async fn repo(app: &App, store: &Store, repo: &str) -> Outcome {
    let key = source_key::repo(repo);
    let span = tracing::info_span!(
        span::GRAPH_BUILD,
        rubato.graph.source = %key,
        rubato.repo = repo,
        rubato.outcome = tracing::field::Empty,
        rubato.reason = tracing::field::Empty,
        nodes = tracing::field::Empty,
        edges = tracing::field::Empty,
    );
    let outcome = async {
        let was_failing = matches!(store.source(&key).await, Ok(Some(row)) if row.error.is_some());
        match build_repo(app, store, repo, &key).await {
            Ok(outcome) => outcome,
            Err((reason, e)) => {
                if let Err(e) = store.record_error(&key, app.clock.now(), &format!("{e:#}")).await {
                    tracing::error!(rubato.graph.source = %key, error = %e, "context graph error not recorded");
                }
                // Once on the way into failing, not on every tick of an outage.
                if !was_failing {
                    tracing::warn!(
                        rubato.graph.source = %key,
                        rubato.reason = reason,
                        error = %format!("{e:#}"),
                        "context graph build failed"
                    );
                }
                Outcome::Failed(reason)
            }
        }
    }
    .instrument(span.clone())
    .await;
    span.record("rubato.outcome", outcome.as_str());
    span.record("rubato.reason", outcome.reason());
    metrics::build(&key, &outcome);
    outcome
}

type Failed = (&'static str, anyhow::Error);

async fn build_repo(app: &App, store: &Store, repo: &str, key: &str) -> Result<Outcome, Failed> {
    let fail = |reason: &'static str| move |e: anyhow::Error| (reason, e);
    let now = app.clock.now();
    let head = app
        .github
        .for_system(repo)
        .default_head(repo)
        .await
        .map_err(fail("head"))?
        .ok_or_else(|| ("head", anyhow::anyhow!("{repo} has no default-branch head")))?;
    let stored = store.source(key).await.map_err(|e| ("store", e.into()))?;
    if let Some(row) = &stored
        && row.content_hash.is_some()
        && row.generator == GENERATOR
        && row.head_sha.as_deref() == Some(head.as_str())
    {
        store
            .mark_checked(key, now)
            .await
            .map_err(|e| ("store", e.into()))?;
        return Ok(Outcome::Unchanged);
    }
    let generation = store
        .begin_build(key, kind::source::REPO)
        .await
        .map_err(|e| ("store", e.into()))?;
    let tarball = tokio::time::timeout(
        TARBALL_DEADLINE,
        app.github
            .for_system(repo)
            .tarball(repo, &head, limits::GRAPH_TARBALL_MAX_BYTES),
    )
    .await
    .map_err(|_| {
        (
            "tarball",
            anyhow::anyhow!("the tarball of {repo} took over {TARBALL_DEADLINE:?}"),
        )
    })?
    .map_err(fail("tarball"))?;
    let extracted = match tarball {
        // Over the cap is a cut source, never a failed build: it says so in every answer.
        Tarball::TooLarge => Extracted {
            truncated: Some("tarball"),
            ..Extracted::default()
        },
        Tarball::Gz(gz) => {
            let repo = repo.to_owned();
            tokio::task::spawn_blocking(move || read_tarball(&gz, &repo))
                .await
                .map_err(|e| ("extract", anyhow::anyhow!("extraction stopped: {e}")))?
                .map_err(fail("extract"))?
        }
    };
    if let Some(cap) = extracted.truncated {
        metrics::truncated(key, cap);
    }
    if !extracted.counts.code.broken_grammars.is_empty() {
        tracing::error!(
            rubato.graph.source = %key,
            grammars = ?extracted.counts.code.broken_grammars,
            "context graph: a grammar's queries did not compile; its files give no symbols"
        );
    }
    let counts = extracted.counts.clone();
    let build = Build {
        source: key.to_owned(),
        kind: kind::source::REPO.into(),
        head_sha: Some(head.clone()),
        map_version: None,
        generator: GENERATOR,
        generated_at: now,
        truncated: extracted.truncated.is_some(),
        nodes: extracted.nodes,
        edges: extracted.edges,
    };
    match store
        .replace_source(Some(generation), build, now)
        .await
        .map_err(|e| ("store", e.into()))?
    {
        Replaced::Lost => Ok(Outcome::Lost),
        Replaced::Unchanged { .. } => Ok(Outcome::Unchanged),
        Replaced::Written {
            nodes,
            edges,
            duplicates,
            ..
        } => {
            let span = tracing::Span::current();
            span.record("nodes", nodes);
            span.record("edges", edges);
            tracing::info!(
                rubato.graph.source = %key,
                head = %head,
                nodes,
                edges,
                duplicates,
                files = counts.files,
                adrs = counts.adrs,
                scenarios = counts.scenarios,
                slices = counts.slices,
                unread_documents = counts.unread_documents,
                symbols = counts.code.symbols,
                imports = counts.code.imports,
                references = counts.code.references,
                unresolved_references = counts.code.unresolved,
                files_with_syntax_errors = counts.code.with_errors,
                "context graph source built"
            );
            Ok(Outcome::Built)
        }
    }
}

/// One pass over every repository source: each repository the loaded maps name and the
/// installation covers, one at a time; then the sources whose repository is gone.
pub async fn tick(app: &App) -> Tick {
    let mut tick = Tick::default();
    let Some(store) = super::store(app) else {
        return tick;
    };
    // Read once: a map that loads while this tick runs is the next tick's, whole. Read twice, a
    // tick could build a workspace and miss its repositories (#355).
    let maps: Vec<(
        crate::kernel::tenancy::WsKey,
        std::sync::Arc<crate::kernel::state::LoadedMap>,
    )> = app
        .maps
        .read()
        .await
        .iter()
        .map(|(ws, m)| (ws.clone(), m.clone()))
        .collect();
    tick.maps = maps.iter().map(|(ws, _)| ws.clone()).collect();
    let named = crate::kernel::state::repos_named_by(maps.iter().map(|(_, m)| m));
    // Every tenant's: a repository uncovered in the tenant that names it is not built.
    let mut uncovered: BTreeSet<String> = BTreeSet::new();
    for t in &app.tenants() {
        uncovered.extend(
            crate::github_poll::uncovered(&app.db, t)
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|r| r.to_ascii_lowercase()),
        );
    }
    let mut wanted = BTreeSet::new();
    for repo in &named {
        // A repository the installation does not cover is a finding in the overview already;
        // asking for it would fail every tick.
        if uncovered.contains(&repo.to_ascii_lowercase()) {
            continue;
        }
        let key = source_key::repo(repo);
        note(&mut tick, &key, self::repo(app, &store, repo).await);
        wanted.insert(key);
    }
    // What the server itself holds: each workspace's map and pins, and the team's shared facts.
    for (ws, loaded) in &maps {
        let key = source_key::workspace(ws.tenant().as_str(), ws.ws());
        let built = match crate::pins::list(&app.db, ws).await {
            Ok(pins) => Ok(workspace::build(
                &super::workspace_label(ws),
                &loaded.map,
                &pins,
            )),
            Err(e) => Err(("pins", e)),
        };
        note(
            &mut tick,
            &key,
            derived(
                app,
                &store,
                &key,
                kind::source::WORKSPACE,
                Some(&loaded.version),
                built,
            )
            .await,
        );
        wanted.insert(key);
    }
    // One team source per tenant (design §6.4): a tenant's shared facts go to its members only.
    let mut by_tenant: std::collections::BTreeMap<crate::kernel::tenancy::TenantId, Vec<_>> =
        Default::default();
    for m in &maps {
        by_tenant
            .entry(m.0.tenant().clone())
            .or_default()
            .push(m.clone());
    }
    for (t, its_maps) in &by_tenant {
        let key = source_key::team(t.as_str());
        let built = team_input(app, t, its_maps)
            .await
            .map(|input| team::build(&input));
        note(
            &mut tick,
            &key,
            derived(app, &store, &key, kind::source::TEAM, None, built).await,
        );
        wanted.insert(key);
    }
    // Never on a tick with no map loaded: the list a companion is sent is the truth, and one
    // bad tick must not empty every copy.
    if !named.is_empty() {
        for row in store.sources().await.unwrap_or_default() {
            if wanted.contains(&row.source) {
                continue;
            }
            if row.kind != kind::source::REPO {
                // A workspace that is no longer held, a tenant with no map left, and the keys
                // of before tenants (`team`, `workspace/<id>`): what was built goes with them.
                if let Ok(true) = store.remove_source(&row.source).await {
                    tracing::info!(rubato.graph.source = %row.source, "context graph source removed");
                    tick.removed.push(row.source);
                }
                continue;
            }
            // Uncovered now, covered before: keep what was built until the map stops naming it.
            let still_named = named
                .iter()
                .any(|r| source_key::repo(r).eq_ignore_ascii_case(&row.source));
            if still_named {
                continue;
            }
            match store.remove_source(&row.source).await {
                Ok(_) => {
                    tracing::info!(rubato.graph.source = %row.source, "context graph source removed");
                    tick.removed.push(row.source);
                }
                Err(e) => {
                    tracing::error!(rubato.graph.source = %row.source, error = %e, "context graph source not removed")
                }
            }
        }
    }
    metrics::observe(
        &store,
        app.config
            .context_graph
            .as_ref()
            .map_or(0, |c| c.regen_secs),
    )
    .await;
    if tick.changed() {
        app.notify("context_graph");
    }
    // Companions are told when what they should hold changed, not on every tick (ADR 0086).
    if !(tick.built.is_empty() && tick.removed.is_empty()) {
        super::serve::announce_all(app).await;
    }
    tick
}

fn note(tick: &mut Tick, key: &str, outcome: Outcome) {
    match outcome {
        Outcome::Built => tick.built.push(key.to_owned()),
        Outcome::Unchanged | Outcome::Lost => tick.unchanged.push(key.to_owned()),
        Outcome::Failed(reason) => tick.failed.push((key.to_owned(), reason)),
    }
}

type Graph = (Vec<GraphNode>, Vec<GraphEdge>);

/// Store a source built from what the server already holds. It is built every tick and its
/// rows are written only when they hash differently, so an unchanged workspace is never
/// announced again.
async fn derived(
    app: &App,
    store: &Store,
    key: &str,
    source_kind: &str,
    map_version: Option<&str>,
    built: Result<Graph, Failed>,
) -> Outcome {
    let span = tracing::info_span!(
        span::GRAPH_BUILD,
        rubato.graph.source = %key,
        rubato.outcome = tracing::field::Empty,
        rubato.reason = tracing::field::Empty,
    );
    let now = app.clock.now();
    let outcome = async {
        let was_failing = matches!(store.source(key).await, Ok(Some(row)) if row.error.is_some());
        let stored: Result<Outcome, Failed> = async {
            let (nodes, edges) = built?;
            let generation = store
                .begin_build(key, source_kind)
                .await
                .map_err(|e| ("store", e.into()))?;
            let truncated =
                nodes.len() > limits::GRAPH_NODES_MAX || edges.len() > limits::GRAPH_EDGES_MAX;
            let build = Build {
                source: key.to_owned(),
                kind: source_kind.to_owned(),
                head_sha: None,
                map_version: map_version.map(str::to_owned),
                generator: GENERATOR,
                generated_at: now,
                truncated,
                nodes: nodes.into_iter().take(limits::GRAPH_NODES_MAX).collect(),
                edges: edges.into_iter().take(limits::GRAPH_EDGES_MAX).collect(),
            };
            Ok(
                match store
                    .replace_source(Some(generation), build, now)
                    .await
                    .map_err(|e| ("store", e.into()))?
                {
                    Replaced::Written { .. } => Outcome::Built,
                    Replaced::Unchanged { .. } => Outcome::Unchanged,
                    Replaced::Lost => Outcome::Lost,
                },
            )
        }
        .await;
        match stored {
            Ok(outcome) => outcome,
            Err((reason, e)) => {
                let _ = store.record_error(key, now, &format!("{e:#}")).await;
                if !was_failing {
                    tracing::warn!(
                        rubato.graph.source = %key,
                        rubato.reason = reason,
                        error = %format!("{e:#}"),
                        "context graph build failed"
                    );
                }
                Outcome::Failed(reason)
            }
        }
    }
    .instrument(span.clone())
    .await;
    span.record("rubato.outcome", outcome.as_str());
    span.record("rubato.reason", outcome.reason());
    metrics::build(key, &outcome);
    outcome
}

/// What the team source is built from, read through the other slices' roots.
async fn team_input(
    app: &App,
    t: &crate::kernel::tenancy::TenantId,
    maps: &[(
        crate::kernel::tenancy::WsKey,
        std::sync::Arc<crate::kernel::state::LoadedMap>,
    )],
) -> Result<team::Input, Failed> {
    let mut repos: Vec<team::RepoFact> = Vec::new();
    for (ws, loaded) in maps {
        for name in loaded.map.repos_named() {
            match repos.iter_mut().find(|r| r.name.eq_ignore_ascii_case(name)) {
                Some(r) => r.workspaces.push(super::workspace_label(ws)),
                None => repos.push(team::RepoFact {
                    name: name.to_owned(),
                    workspaces: vec![super::workspace_label(ws)],
                }),
            }
        }
    }
    // Only this tenant's pins, issues, plans and pull requests (design §6.4).
    let mut pinned = BTreeSet::new();
    for (ws, _) in maps {
        pinned.extend(
            crate::pins::list(&app.db, ws)
                .await
                .map_err(|e| ("pins", e))?
                .into_iter()
                .map(|p| (p.issue.repo, p.issue.number)),
        );
    }
    let mut input = team::Input {
        repos,
        pinned,
        ..Default::default()
    };
    {
        input.issues.extend(
            crate::github_poll::all_issue_meta(&app.db, t)
                .await
                .map_err(|e| ("issues", e))?
                .into_iter()
                .map(|(issue, m)| {
                    (
                        issue,
                        team::IssueFact {
                            title: m.title,
                            state: m.github_state,
                            url: m.url,
                        },
                    )
                }),
        );
        input.authors.extend(
            crate::github_poll::open_issue_authors(&app.db, t)
                .await
                .map_err(|e| ("issues", e))?,
        );
        input.plans.extend(
            crate::plans::all(&app.db, t)
                .await
                .map_err(|e| ("plans", e))?
                .into_iter()
                .filter_map(|row| {
                    Some(team::PlanFact {
                        issue: row.issue,
                        branch: row.branch,
                        path: row.path,
                        plan: row.plan?,
                    })
                }),
        );
        input.pulls.extend(
            crate::github_poll::repo_pulls(&app.db, t)
                .await
                .map_err(|e| ("pulls", e))?
                .into_iter()
                .flat_map(|r| r.pulls),
        );
    }
    let team::Input {
        repos,
        pinned,
        issues,
        authors,
        plans,
        pulls,
        ..
    } = input;
    Ok(team::Input {
        repos,
        pinned,
        issues,
        authors,
        app_login: app.github.app_login(),
        plans,
        pulls,
    })
}

/// How soon the timer looks again while a map is missing: at start the maps may still be on
/// their way, and a server that waited a whole interval for them would show no graph for it.
const NO_MAP_RETRY: Duration = Duration::from_secs(5);

/// How long until the next tick: soon while the last one saw no map, or a map has loaded that it
/// did not see. What it saw decides, not whether one is loaded now: a map that loaded while the
/// tick ran would otherwise wait a whole interval, and every companion's copy with it (#355).
pub(super) async fn wait_after(app: &App, ticked: &Tick, every: Duration) -> Duration {
    let missed = !app
        .maps
        .read()
        .await
        .keys()
        .all(|ws| ticked.maps.contains(ws));
    if ticked.maps.is_empty() || missed {
        every.min(NO_MAP_RETRY)
    } else {
        every
    }
}

/// The timer: a tick at start, then one every `every`, until shutdown. While no map is loaded
/// it looks again after a few seconds. It never ends on an error; a failing source is a
/// recorded failure, not a dead task.
pub async fn run(app: App, every: Duration, mut shutdown: tokio::sync::watch::Receiver<bool>) {
    loop {
        let ticked = tick(&app).await;
        let wait = wait_after(&app, &ticked, every).await;
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = shutdown.changed() => return,
        }
    }
}
