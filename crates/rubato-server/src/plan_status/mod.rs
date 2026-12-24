//! Slice `plan_status`: where the plan of each launched session stands, pushed to the companion
//! that runs it (ADR 0071, plan 226 §4), so its agent's `plan_status` tool can answer. Derived
//! from the overview's `IssueSummary` (the draft with its own fit, the review, the counted
//! approval with its version, the plan on the branch); never stored, never an input to progress.
//!
//! Driven by the composition root only: on every poll tick with the overviews `refresh` built,
//! and right after a companion is welcomed (the kernel's broadcast), from the last tick's
//! statuses, when a topic or a room changed, the team's part alone, and when a launch is new,
//! as a tick does. Names `launch` (which companion a launch went to, and its
//! workspace) and `topics` (what the team settled around the issue, ADR 0093). Named by
//! nobody but the composition root: `overview` names `companion_link`, so `companion_link` may
//! not name this slice. Owns no table; its state is in memory (`App::slots`).

use crate::kernel::state::App;
use crate::{launch, topics};
use chrono::{DateTime, Utc};
use opentelemetry::KeyValue;
use rubato_protocol::otel::attr;
use rubato_protocol::{
    BranchStatus, DraftStatus, IssueSummary, PlanStatus, ServerMessage, SessionStatus, TeamContext,
    capability,
};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use uuid::Uuid;

/// The statuses last derived, by launch (with the companion it went to), and the ones last sent
/// on each companion socket.
#[derive(Default)]
struct Pushes {
    derived: Mutex<HashMap<Uuid, (Uuid, PlanStatus)>>,
    sent: Mutex<HashMap<(Uuid, Uuid), HashMap<Uuid, PlanStatus>>>,
    /// The live launches the last tick looked at, with a status or not.
    looked_at: Mutex<HashSet<Uuid>>,
    /// Held while statuses are derived and sent: a tick and a changed topic that crossed could
    /// leave a companion with the older of the two.
    turn: tokio::sync::Mutex<()>,
}

/// Where launch `launch_id`'s plan stands, from its issue's summary. `branch` is the session's
/// branch: a draft on another branch is not this launch's.
pub fn derive(
    summary: &IssueSummary,
    launch_id: Uuid,
    branch: Option<&str>,
    now: DateTime<Utc>,
) -> PlanStatus {
    let draft = summary
        .draft
        .as_ref()
        .filter(|d| branch.is_none_or(|b| b == d.branch))
        .map(|d| DraftStatus {
            rev: d.rev,
            at: d.at,
            plan_sha: d.plan_sha.clone(),
            fits: d.fits == Some(true),
        });
    let branch_plan = summary.plan.as_ref().map(|p| BranchStatus {
        sha: summary.plan_sha.clone().unwrap_or_default(),
        carries_approval: p.approval.is_some(),
    });
    PlanStatus {
        team: None,
        launch_id,
        as_of: now,
        draft,
        review: summary.review.clone(),
        approval: summary.approval.clone(),
        branch: branch_plan,
    }
}

/// The same status, whenever it was derived.
fn same(a: &PlanStatus, b: &PlanStatus) -> bool {
    PlanStatus {
        as_of: b.as_of,
        ..a.clone()
    } == *b
}

fn count(app: &App, reason: &'static str, outcome: &'static str) {
    app.metrics.plan_status_sent.add(
        1,
        &[
            KeyValue::new(attr::DROP_REASON, reason),
            KeyValue::new(attr::OUTCOME, outcome),
        ],
    );
}

fn send(app: &App, companion_id: Uuid, s: PlanStatus, reason: &'static str) -> bool {
    let ok = app.send_to_companion(companion_id, ServerMessage::PlanStatus(Box::new(s)));
    count(app, reason, if ok { "sent" } else { "offline" });
    ok
}

/// Connected companions that take `PlanStatus`, with their socket ids. A companion's
/// capabilities are kept after it disconnects, so only connected ones are asked.
fn takers(app: &App) -> Vec<(Uuid, Uuid)> {
    app.connected_companions()
        .into_iter()
        .filter(|c| app.announced(*c, capability::AGENT_MCP))
        .filter_map(|c| Some((c, app.companion_conn(c)?)))
        .collect()
}

/// What the team settled around the launch's issue, for a companion that takes it (ADR 0093).
async fn team(
    app: &App,
    companion: Uuid,
    launch_id: Uuid,
    target: &launch::LaunchTarget,
) -> Option<TeamContext> {
    if !app.announced(companion, capability::TOPICS) {
        return None;
    }
    let ws = launch::ws_key(app, target)?;
    topics::team_context(app, &ws, &target.issue, &target.user, target.launched_at)
        .await
        .inspect_err(|e| {
            tracing::warn!(rubato.launch_id = %launch_id, error = %format!("{e:#}"), "team context not derived");
        })
        .ok()
}

/// The launches connected companions run now.
fn live_launches(app: &App, companions: &[(Uuid, Uuid)]) -> HashSet<Uuid> {
    app.latest_sessions()
        .iter()
        .filter(|s| s.status != SessionStatus::Ended)
        .filter(|s| companions.iter().any(|(c, _)| *c == s.companion_id))
        .filter_map(|s| s.launch_id)
        .collect()
}

/// Whether a launch runs that no tick has looked at: its agent reads "unknown" until one does.
pub fn has_new(app: &App) -> bool {
    let pushes = app.slots.get::<Pushes>();
    let looked_at = pushes.looked_at.lock().unwrap();
    !live_launches(app, &takers(app)).is_subset(&looked_at)
}

/// Every poll tick, and when a launch is new: derive each live launch's status from its own workspace's overview and send
/// what changed since the last one sent on that companion's socket (`welcome` for a socket not
/// sent on yet, `change` otherwise).
pub async fn on_tick(app: &App, built: &[(crate::kernel::tenancy::WsKey, Vec<IssueSummary>)]) {
    let pushes = app.slots.get::<Pushes>();
    let _turn = pushes.turn.lock().await;
    let now = Utc::now();
    let companions = takers(app);
    *pushes.looked_at.lock().unwrap() = live_launches(app, &companions);
    let sessions = app.latest_sessions();
    let mut derived = HashMap::new();
    for (c, conn) in &companions {
        for s in sessions
            .iter()
            .filter(|s| s.companion_id == *c && s.status != SessionStatus::Ended)
        {
            let Some(l) = s.launch_id else { continue };
            let target = match launch::acting_target(app, l).await {
                Ok(Some(t)) if t.companion_id == *c => t,
                Ok(_) => continue,
                Err(e) => {
                    tracing::warn!(rubato.companion_id = %c, rubato.launch_id = %l, error = %format!("{e:#}"), "plan status not derived");
                    continue;
                }
            };
            let Some(summary) = built
                .iter()
                .find(|(ws, _)| launch::ws_key(app, &target).as_ref() == Some(ws))
                .and_then(|(_, issues)| issues.iter().find(|i| i.issue == target.issue))
            else {
                count(app, "change", "no_summary");
                continue;
            };
            let mut st = derive(summary, l, s.branch.as_deref(), now);
            st.team = team(app, *c, l, &target).await;
            derived.insert(l, (*c, st.clone()));
            let mut sent = pushes.sent.lock().unwrap();
            let first = !sent.contains_key(&(*c, *conn));
            let last = sent.entry((*c, *conn)).or_default();
            if last.get(&l).is_some_and(|p| same(p, &st)) {
                continue;
            }
            if send(
                app,
                *c,
                st.clone(),
                if first { "welcome" } else { "change" },
            ) {
                last.insert(l, st);
            }
        }
    }
    *pushes.derived.lock().unwrap() = derived;
    let current: HashSet<(Uuid, Uuid)> = companions.into_iter().collect();
    pushes
        .sent
        .lock()
        .unwrap()
        .retain(|k, _| current.contains(k));
}

/// Right after a topic or a room changed: the team's context of each launch it changed for, with
/// the plan as the last tick found it. An agent told that its question is answered reads the
/// answer at once, not a tick later. The next tick corrects anything this missed.
pub async fn on_topics(app: &App) {
    let pushes = app.slots.get::<Pushes>();
    let _turn = pushes.turn.lock().await;
    let known: Vec<(Uuid, Uuid)> = pushes
        .derived
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, (c, _))| app.announced(*c, capability::TOPICS))
        .map(|(l, (c, _))| (*l, *c))
        .collect();
    for (l, c) in known {
        let Some(conn) = app.companion_conn(c) else {
            continue;
        };
        let target = match launch::acting_target(app, l).await {
            Ok(Some(t)) if t.companion_id == c => t,
            Ok(_) => continue,
            Err(e) => {
                tracing::warn!(rubato.launch_id = %l, error = %format!("{e:#}"), "team context not derived");
                continue;
            }
        };
        let Some(now) = team(app, c, l, &target).await else {
            continue;
        };
        // A tick may have derived a newer plan meanwhile: only the team's part is replaced.
        let st = {
            let mut derived = pushes.derived.lock().unwrap();
            let Some((_, st)) = derived.get_mut(&l) else {
                continue;
            };
            if st.team.as_ref() == Some(&now) {
                continue;
            }
            st.team = Some(now);
            st.as_of = Utc::now();
            st.clone()
        };
        if send(app, c, st.clone(), "topics") {
            let mut sent = pushes.sent.lock().unwrap();
            sent.entry((c, conn)).or_default().insert(l, st);
        }
    }
}

/// Right after a companion is welcomed: its live launches' last derived statuses on its new
/// socket, without building an overview. The next tick corrects anything this missed.
pub async fn on_welcome(app: &App, companion_id: Uuid) {
    if !app.announced(companion_id, capability::AGENT_MCP) {
        return;
    }
    let Some(conn) = app.companion_conn(companion_id) else {
        return;
    };
    let live: HashSet<Uuid> = app
        .latest_sessions()
        .iter()
        .filter(|s| s.companion_id == companion_id && s.status != SessionStatus::Ended)
        .filter_map(|s| s.launch_id)
        .collect();
    let pushes = app.slots.get::<Pushes>();
    let derived: Vec<(Uuid, PlanStatus)> = pushes
        .derived
        .lock()
        .unwrap()
        .iter()
        .filter(|(l, (c, _))| *c == companion_id && live.contains(*l))
        .map(|(l, (_, s))| (*l, s.clone()))
        .collect();
    let mut sent = pushes.sent.lock().unwrap();
    let on_socket = sent.entry((companion_id, conn)).or_default();
    let mut n = 0;
    for (l, s) in derived {
        if send(app, companion_id, s.clone(), "welcome") {
            on_socket.insert(l, s);
            n += 1;
        }
    }
    tracing::info!(rubato.companion_id = %companion_id, launches = n, "plan status pushed after welcome");
}

#[cfg(test)]
mod tests;
