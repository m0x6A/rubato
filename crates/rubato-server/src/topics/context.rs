//! What a launched agent may read of the team's discussion (ADR 0093): `PlanStatus.team`, for its
//! companion's `team_context` tool. Only what its owner started it on, said, or let through:
//! goals its issue was under before the launch or that the owner put it under, the room's talk
//! from before the launch, answers the owner gave or passed on, changes the owner passed on, and
//! agreements the owner is party to. A teammate's words by any other way are not here, however
//! they are related to the issue (ADR 0050, ADR 0057).

use super::acts::added;
use super::store::{self, Link};
use crate::kernel::state::App;
use crate::kernel::tenancy::WsKey;
use crate::rooms;
use anyhow::Result;
use chrono::{DateTime, Utc};
use rubato_protocol::topic::limits::{CONTEXT_EACH_MAX, TALK_MAX_CHARS};
use rubato_protocol::{
    IssueRef, TeamAgreement, TeamAnswer, TeamChange, TeamContext, TeamGoal, TeamSaid, Topic,
    TopicKind, TopicState,
};

pub async fn team_context(
    app: &App,
    ws: &WsKey,
    issue: &IssueRef,
    owner: &str,
    launched_at: DateTime<Utc>,
) -> Result<TeamContext> {
    // However long ago: what was settled still holds.
    let topics = store::of_issue(&app.db, ws, issue).await?;
    let talk = rooms::talk_before_plan(app, ws.tenant(), issue, launched_at).await?;
    Ok(build(&topics, talk, owner, launched_at))
}

/// The newest of the talk that fits, oldest first.
fn newest_talk(talk: Vec<(String, String)>) -> Vec<TeamSaid> {
    let mut left = TALK_MAX_CHARS;
    let mut out: Vec<TeamSaid> = Vec::new();
    for (author, text) in talk.into_iter().rev() {
        let n = text.chars().count();
        if n > left {
            break;
        }
        left -= n;
        out.push(TeamSaid { author, text });
    }
    out.reverse();
    out
}

/// The newest that fit, oldest first, as they were settled.
fn newest<T>(all: impl Iterator<Item = T>) -> Vec<T> {
    let mut out: Vec<T> = all.take(CONTEXT_EACH_MAX).collect();
    out.reverse();
    out
}

/// `topics` are the issue's, newest first.
fn build(
    topics: &[(Topic, Option<Link>)],
    talk: Vec<(String, String)>,
    owner: &str,
    launched_at: DateTime<Utc>,
) -> TeamContext {
    let is_owner = |p: &str| p.eq_ignore_ascii_case(owner);
    let of = |kind: TopicKind, state: TopicState| {
        topics
            .iter()
            .filter(move |(t, _)| t.kind == kind && t.state == state)
    };
    TeamContext {
        talk: newest_talk(talk),
        // When the issue came under the goal, not when the goal was raised: an old goal put on
        // the issue now is a new thing said to its agent.
        goals: newest(
            of(TopicKind::Goal, TopicState::Open)
                .filter(|(_, l)| {
                    l.as_ref()
                        .is_some_and(|l| l.at < launched_at || is_owner(&l.by))
                })
                .map(|(t, _)| TeamGoal {
                    goal: t.text.clone(),
                    why: t.why.clone(),
                }),
        ),
        // Passed on by whoever asked it: another owner's Send speaks for their agent alone.
        answers: newest(
            of(TopicKind::Question, TopicState::Settled).filter_map(|(t, _)| {
                let o = t.outcome.as_ref()?;
                (is_owner(&o.by) || (t.passed_at.is_some() && is_owner(&t.asked_by))).then(|| {
                    TeamAnswer {
                        question: t.text.clone(),
                        answer: o.said(),
                        by: o.by.clone(),
                    }
                })
            }),
        ),
        changes: newest(
            of(TopicKind::Changes, TopicState::Open).filter_map(|(t, _)| {
                let passed = t.passed_at?;
                let d = t.draft.as_ref();
                t.asked_of.iter().any(|p| is_owner(p)).then(|| {
                    let mut let_through = t.clone();
                    let_through.replies.retain(|r| r.at <= passed);
                    TeamChange {
                        by: t.asked_by.clone(),
                        text: t.text.clone(),
                        section: d.and_then(|d| d.section.clone()),
                        quote: d.and_then(|d| d.quote.clone()),
                        added: added(&let_through).map(str::to_owned).collect(),
                    }
                })
            }),
        ),
        agreements: newest(
            of(TopicKind::Agreement, TopicState::Settled)
                .filter(|(t, _)| t.agreed.iter().any(|a| is_owner(a)))
                .map(|(t, _)| TeamAgreement {
                    seam: t.part.clone().unwrap_or_default(),
                    text: t.text.clone(),
                    agreed_by: t.agreed.clone(),
                }),
        ),
    }
}
