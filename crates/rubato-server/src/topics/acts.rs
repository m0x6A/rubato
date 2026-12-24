//! What is done to a topic: by a person, by an agent (it may only ask), and by an approval.

use super::handlers::{Team, bounded, optional, options, people_of};
use super::store;
use crate::kernel::state::App;
use crate::kernel::tenancy::{TenantId, WsKey};
use crate::{launch, session_messages};
use anyhow::Result;
use opentelemetry::KeyValue;
use rubato_protocol::otel::attr;
use rubato_protocol::topic::{limits, reason};
use rubato_protocol::{
    AgentQuestion, IssueRef, SessionMessageKind, SessionStatus, Topic, TopicAct, TopicKind,
    TopicOutcome, TopicReply, TopicState, WebResource,
};
use uuid::Uuid;

/// Count it, log it, and tell the tenant's browsers.
pub(super) fn told(app: &App, t: &TenantId, topic: &Topic, act: &'static str, who: &str) {
    app.metrics.topics.add(
        1,
        &[
            KeyValue::new(attr::TOPIC_KIND, topic.kind.name()),
            KeyValue::new(attr::TOPIC_ACT, act),
        ],
    );
    tracing::info!(
        rubato.tenant = %t,
        rubato.topic.id = %topic.id,
        rubato.topic.kind = topic.kind.name(),
        rubato.topic.act = act,
        rubato.issue = topic.issue.as_ref().map(tracing::field::display),
        rubato.user = %who,
        "topic changed"
    );
    app.notify_resource(t, WebResource::Topics);
}

/// Do `act`, which `topic::act_refusal` allowed. The inner error is why it could not be done
/// after all: its text, or someone was faster. `Some(delivered)` for a pass-on.
pub(super) async fn apply(
    app: &App,
    ws: &WsKey,
    team: &Team,
    one: &Topic,
    act: &TopicAct,
    who: &str,
) -> Result<std::result::Result<Option<bool>, &'static str>> {
    let (t, now) = (ws.tenant(), app.clock.now());
    let end = |option, text| TopicOutcome {
        option,
        text,
        by: who.to_owned(),
        at: now,
    };
    macro_rules! ok {
        ($e:expr) => {
            match $e {
                Ok(v) => v,
                Err(why) => return Ok(Err(why)),
            }
        };
    }
    match act {
        TopicAct::Reply { id, text } => {
            let r = TopicReply {
                id: *id,
                author: who.to_owned(),
                text: ok!(bounded(text, limits::REPLY_MAX_CHARS)),
                at: now,
            };
            store::reply(&app.db, t, one.id, &r).await?;
        }
        TopicAct::Answer { option, text } => {
            let text = ok!(optional(text.as_deref(), limits::REPLY_MAX_CHARS));
            if option.as_ref().is_some_and(|o| !one.options.contains(o))
                || (option.is_none() && text.is_none())
            {
                return Ok(Err(reason::NO_ANSWER));
            }
            let outcome = end(option.clone(), text);
            if !store::close(&app.db, t, one.id, TopicState::Settled, &outcome).await? {
                return Ok(Err(reason::CLOSED));
            }
            // The owner answering their own agent is the owner passing it on.
            if one.launch_id.is_some() && one.asked_by.eq_ignore_ascii_case(who) {
                let answered = Topic {
                    state: TopicState::Settled,
                    outcome: Some(outcome),
                    ..one.clone()
                };
                // The answer stands even when sending it failed: the owner can still press Send.
                return Ok(match pass_on(app, t, &answered, who).await {
                    Ok(delivered) => Ok(delivered),
                    Err(e) => {
                        tracing::error!(rubato.topic.id = %one.id, error = %format!("{e:#}"), "sending an answer to the owner's agent failed");
                        Ok(None)
                    }
                });
            }
        }
        TopicAct::Agree { text } => {
            let agreed = store::agree(&app.db, t, one.id, who, text, now, |p| team.has(p));
            if !agreed.await? {
                return Ok(Err(reason::REWORDED));
            }
        }
        TopicAct::Reword { from, text } => {
            let text = ok!(bounded(text, limits::TEXT_MAX_CHARS));
            let has = |p: &str| team.has(p);
            if !store::reword(&app.db, t, one.id, who, from, &text, now, has).await? {
                return Ok(Err(reason::REWORDED));
            }
        }
        TopicAct::Made => {
            if !store::made(&app.db, t, one.id, Some(now)).await? {
                return Ok(Err(reason::CLOSED));
            }
        }
        TopicAct::NotYet { text } => {
            let text = ok!(optional(text.as_deref(), limits::REPLY_MAX_CHARS));
            if !store::made(&app.db, t, one.id, None).await? {
                return Ok(Err(reason::CLOSED));
            }
            if let Some(text) = text {
                let r = TopicReply {
                    id: Uuid::new_v4(),
                    author: who.to_owned(),
                    text,
                    at: now,
                };
                store::reply(&app.db, t, one.id, &r).await?;
            }
        }
        TopicAct::Done { text } => {
            let text = ok!(optional(text.as_deref(), limits::REPLY_MAX_CHARS));
            if !store::close(&app.db, t, one.id, TopicState::Settled, &end(None, text)).await? {
                return Ok(Err(reason::CLOSED));
            }
        }
        TopicAct::Withdraw => {
            if !store::close(&app.db, t, one.id, TopicState::Withdrawn, &end(None, None)).await? {
                return Ok(Err(reason::CLOSED));
            }
        }
        TopicAct::Seen { up_to } => store::seen(&app.db, t, one.id, (*up_to).min(now)).await?,
        TopicAct::PassOn { .. } => {
            return Ok(match pass_on(app, t, one, who).await? {
                Some(delivered) => Ok(Some(delivered)),
                None => Err(reason::NOTHING_TO_PASS),
            });
        }
        TopicAct::SetIssues { issues } => {
            if issues.len() > limits::ISSUES_MAX {
                return Ok(Err(reason::TOO_MANY));
            }
            store::set_issues(&app.db, t, one.id, issues, who, now).await?;
        }
    }
    Ok(Ok(None))
}

/// Send it once: `None` when someone was faster, else whether a live session was told. One that
/// was not is told by `team_context` when it starts. A send that failed can be pressed again.
async fn pass_on(app: &App, t: &TenantId, one: &Topic, who: &str) -> Result<Option<bool>> {
    let rev = match (&one.draft, &one.issue) {
        (Some(d), Some(issue)) => crate::plan_drafts::newest_revisions(&app.db, t)
            .await?
            .get(&(issue.clone(), d.branch.clone()))
            .map(|(_, rev)| *rev),
        _ => None,
    };
    if !store::claim_pass(&app.db, t, one.id, rev, app.clock.now()).await? {
        return Ok(None);
    }
    match send(app, one, who).await {
        Ok(delivered) => Ok(Some(delivered)),
        Err(e) => {
            store::release_pass(&app.db, t, one.id).await?;
            Err(e)
        }
    }
}

/// What whoever asked for changes added to them since, oldest first.
pub(super) fn added(one: &Topic) -> impl Iterator<Item = &str> {
    one.replies
        .iter()
        .filter(|r| r.author.eq_ignore_ascii_case(&one.asked_by))
        .map(|r| r.text.as_str())
}

/// What the agent is told, in at most `max` characters: a text that had to be cut says so and
/// where the whole of it is, so nobody takes a part for all.
pub(super) fn bounded_message(one: &Topic, max: usize) -> String {
    const CUT: &str = "\n\n(Cut here: call team_context for all of it.)";
    let whole = message(one);
    if whole.chars().count() <= max {
        return whole;
    }
    let keep = max.saturating_sub(CUT.chars().count());
    let part: String = whole.chars().take(keep).collect();
    format!("{part}{CUT}")
}

/// What the agent is told, as its owner's own message.
pub(super) fn message(one: &Topic) -> String {
    match one.kind {
        TopicKind::Changes => {
            let d = one.draft.as_ref();
            let mut head = format!("{} asks for changes to the plan", one.asked_by);
            if let Some(d) = d {
                head.push_str(&format!(" (revision {}", d.rev));
                if let Some(s) = &d.section {
                    head.push_str(&format!(", section \"{s}\""));
                }
                head.push(')');
            }
            head.push_str(":\n\n");
            if let Some(q) = d.and_then(|d| d.quote.as_deref()) {
                for l in q.lines() {
                    head.push_str(&format!("> {l}\n"));
                }
                head.push('\n');
            }
            head.push_str(&one.text);
            // The newest first: it is why the owner sends it again.
            for a in added(one).collect::<Vec<_>>().into_iter().rev() {
                head.push_str(&format!("\n\nAdded: {a}"));
            }
            if let Some(w) = &one.why {
                head.push_str(&format!("\n\nWhy: {w}"));
            }
            head
        }
        _ => {
            let (by, said) = one
                .outcome
                .as_ref()
                .map(|o| (o.by.as_str(), o.said()))
                .unwrap_or(("the team", String::new()));
            let whose = if one.launch_id.is_some() {
                "your"
            } else {
                "my"
            };
            format!(
                "The answer to {whose} question \"{}\", by {by}: {said}",
                one.text
            )
        }
    }
}

/// Queue the message for the owner's own live session on the issue: the one that asked when it
/// is still there, else their newest. False when none is: `team_context` tells the next one.
async fn send(app: &App, one: &Topic, who: &str) -> Result<bool> {
    let Some(issue) = &one.issue else {
        return Ok(false);
    };
    let mut live: Vec<_> = app
        .latest_sessions()
        .into_iter()
        .filter(|s| {
            s.status != SessionStatus::Ended
                && s.user.eq_ignore_ascii_case(who)
                && s.issue.as_ref() == Some(issue)
                && s.launch_id.is_some()
        })
        .collect();
    live.sort_by_key(|s| (s.launch_id == one.launch_id, s.last_seen));
    for s in live.iter().rev() {
        let Some(launch_id) = s.launch_id else {
            continue;
        };
        // A snapshot only claims a launch; the row says whose it is.
        let Some(target) = launch::acting_target(app, launch_id).await? else {
            continue;
        };
        if !target.user.eq_ignore_ascii_case(who) || target.companion_id != s.companion_id {
            continue;
        }
        let max = app.config.limits.session_message_max_chars as usize;
        let kind = SessionMessageKind::Chat {
            text: bounded_message(one, max),
            author: who.to_owned(),
        };
        return Ok(session_messages::enqueue(
            app,
            launch_id,
            kind,
            who,
            session_messages::CHAT_PRIORITY,
        )
        .await?
        .is_some());
    }
    Ok(false)
}

/// A launched agent's question (ADR 0093). `Err` says why it was not taken. The launch must be
/// one that went to this companion; the topic is raised for its owner, about its own issue, and
/// put to the people of the part it names, or to the owner.
pub async fn on_question(
    app: &App,
    companion_id: Uuid,
    q: &AgentQuestion,
) -> Result<std::result::Result<IssueRef, &'static str>> {
    let Some(target) = launch::acting_target(app, q.launch_id)
        .await?
        .filter(|t| t.companion_id == companion_id)
    else {
        return Ok(Err("not_this_companion"));
    };
    let Some(ws) = launch::ws_key(app, &target) else {
        return Ok(Err("no_workspace"));
    };
    let parsed = (|| {
        Ok((
            bounded(&q.text, limits::TEXT_MAX_CHARS)?,
            optional(q.why.as_deref(), limits::WHY_MAX_CHARS)?,
            options(&q.options)?,
        ))
    })();
    let (text, why, options) = match parsed {
        Ok(p) => p,
        Err(why) => return Ok(Err(why)),
    };
    // A replay is the question that is there, however many are open.
    if store::exists(&app.db, ws.tenant(), q.id).await? {
        return Ok(Ok(target.issue));
    }
    if store::open_of_launch(&app.db, ws.tenant(), q.launch_id).await?
        >= limits::OPEN_PER_LAUNCH_MAX
    {
        return Ok(Err(reason::TOO_MANY));
    }
    let team = Team::of(app, ws.tenant()).await?;
    let map = app.map_of(&ws).await;
    // An id the map does not have is dropped, not refused: the question still stands.
    let part = q.part.clone().filter(|p| {
        map.as_ref().is_some_and(|m| {
            m.map.nodes.iter().any(|n| n.id == *p) || m.map.seams.iter().any(|s| s.id == *p)
        })
    });
    let mut asked_of = match (&map, &part) {
        (Some(m), Some(p)) => people_of(&m.map, p),
        _ => vec![],
    };
    asked_of.retain(|p| team.has(p));
    if asked_of.is_empty() {
        asked_of.push(target.user.clone());
    }
    let one = Topic {
        id: q.id,
        kind: TopicKind::Question,
        text,
        why,
        options,
        issue: Some(target.issue.clone()),
        issues: vec![],
        draft: None,
        part,
        asked_by: target.user.clone(),
        launch_id: Some(q.launch_id),
        asked_of,
        agreed: vec![],
        at: app.clock.now(),
        state: TopicState::Open,
        outcome: None,
        passed_at: None,
        passed_rev: None,
        made_at: None,
        waits_for: vec![],
        pass_by: None,
        to_check: false,
        replies: vec![],
        seen_at: None,
        news_at: None,
    };
    if store::insert(&app.db, &ws, &one).await? {
        told(app, ws.tenant(), &one, "raise", &target.user);
    }
    Ok(Ok(target.issue))
}

/// Someone left the team: agreements that waited for them alone are reached. In the removal's own
/// transaction, with who is left. Returns how many.
pub async fn leave_person(
    conn: &mut sqlx::SqliteConnection,
    t: &TenantId,
    members: &[String],
    at: chrono::DateTime<chrono::Utc>,
) -> Result<u64> {
    store::settle_without(conn, t, members, at).await
}

/// The open requests for changes to the draft on `branch`, and who asked: an approval stops at
/// them, and goes past only those its approver names (ADR 0093).
pub async fn open_changes(
    app: &App,
    t: &TenantId,
    issue: &IssueRef,
    branch: &str,
) -> Result<Vec<(Uuid, String)>> {
    Ok(store::open_on_branch(&app.db, t, issue, branch)
        .await?
        .into_iter()
        .filter(|o| o.kind == TopicKind::Changes)
        .map(|o| (o.id, o.asked_by))
        .collect())
}

/// The draft on `branch` was approved: requests to look at it have nothing left to wait for, nor
/// have the changes the approver went `past`. Changes asked for meanwhile stay open.
pub async fn on_approved(
    app: &App,
    t: &TenantId,
    issue: &IssueRef,
    branch: &str,
    by: &str,
    past: &[Uuid],
) {
    let done = async {
        for one in store::open_on_branch(&app.db, t, issue, branch).await? {
            if one.kind != TopicKind::Review && !past.contains(&one.id) {
                continue;
            }
            let outcome = TopicOutcome {
                option: None,
                text: Some("The plan was approved.".into()),
                by: by.to_owned(),
                at: app.clock.now(),
            };
            if store::close(&app.db, t, one.id, TopicState::Settled, &outcome).await? {
                told(app, t, &one, "approved", by);
            }
        }
        anyhow::Ok(())
    };
    if let Err(e) = done.await {
        tracing::error!(rubato.issue = %issue, error = %format!("{e:#}"), "settling an approved draft's topics failed");
    }
}

/// Every tick: how long the oldest question of a live agent has waited. `AgentQuestionWaiting` fires
/// on it: an agent that asked stands still until someone answers.
pub async fn record_gauges(app: &App) -> Result<()> {
    let now = app.clock.now();
    // A question whose session has ended, or sleeps with its laptop, holds nobody up now: the
    // last snapshot of a companion that left still names its sessions.
    let here = app.connected_companions();
    let live: std::collections::HashSet<Uuid> = app
        .latest_sessions()
        .iter()
        .filter(|s| s.status != SessionStatus::Ended && here.contains(&s.companion_id))
        .filter_map(|s| s.launch_id)
        .collect();
    let mut oldest = 0;
    for t in &app.tenants() {
        for (launch, at) in store::open_agent_questions(&app.db, t).await? {
            if live.contains(&launch) {
                oldest = oldest.max((now - at).num_seconds().max(0) as u64);
            }
        }
    }
    app.metrics.topics_oldest_agent_question.record(oldest, &[]);
    Ok(())
}

#[cfg(test)]
pub(super) async fn derived(app: &App, ws: &WsKey, id: Uuid) -> Topic {
    let team = Team::of(app, ws.tenant()).await.unwrap();
    let mut one = store::get(&app.db, ws, id).await.unwrap().unwrap();
    super::handlers::derive(app, ws.tenant(), &team, std::slice::from_mut(&mut one))
        .await
        .unwrap();
    one
}
