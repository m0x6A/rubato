//! `GET`, `POST /api/topics` and `POST /api/topics/{topic_id}`, map-scoped: a goal and an
//! agreement are a workspace's. Every member reads them and acts as themselves.

use super::{acts, store};
use crate::auth::CurrentUser;
use crate::kernel::http::Ws;
use crate::kernel::state::App;
use crate::kernel::tenancy::{TenantId, WsKey};
use crate::{plan_drafts, rooms, tenants};
use anyhow::Result;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use chrono::Duration;
use rubato_protocol::topic::{limits, reason, routes};
use rubato_protocol::{
    NewTopic, SystemMap, Topic, TopicAct, TopicActed, TopicKind, TopicOutcome, TopicState,
    TopicsView, topic,
};
use serde_json::{Value, json};
use std::collections::HashSet;
use uuid::Uuid;

pub(super) type Refused = (StatusCode, Json<Value>);

/// How long a settled or withdrawn topic stays in the list.
const SHOWN_DAYS: i64 = 90;

pub(super) fn internal(e: anyhow::Error) -> Refused {
    tracing::error!(slice = "topics", error = %format!("{e:#}"), "topics failed");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "reason": "internal" })),
    )
}

/// The team: its members' logins, and whether a login is one of them. In local development every
/// login is (ADR 0088), and the ones that have logged in are listed.
pub(super) struct Team {
    pub names: Vec<String>,
    anyone: bool,
}

impl Team {
    pub async fn of(app: &App, t: &TenantId) -> Result<Team> {
        let anyone = tenants::member_logins(app, t).await?.is_none();
        let names = if anyone {
            crate::auth::logins(&app.db).await?
        } else {
            tenants::members(&app.db, t.as_str())
                .await?
                .into_iter()
                .map(|m| m.login)
                .collect()
        };
        Ok(Team { names, anyone })
    }

    pub fn has(&self, login: &str) -> bool {
        self.anyone || self.names.iter().any(|n| n.eq_ignore_ascii_case(login))
    }
}

/// Each topic with what is derived about it: whether its draft moved on, who it waits for, and
/// whose agent it still has something for.
pub(super) async fn derive(
    app: &App,
    t: &TenantId,
    team: &Team,
    topics: &mut [Topic],
) -> Result<()> {
    let newest = plan_drafts::newest_revisions(&app.db, t).await?;
    for one in topics {
        if let (TopicKind::Changes, Some(d), Some(issue)) = (one.kind, &one.draft, &one.issue) {
            // A revision from before the owner passed them on, or without it, answers nobody.
            one.to_check = one.made_at.is_some()
                || one.passed_rev.is_some_and(|passed| {
                    newest
                        .get(&(issue.clone(), d.branch.clone()))
                        .is_some_and(|(_, rev)| *rev > passed)
                });
        }
        one.waits_for = topic::waits_for(one, |p| team.has(p));
        one.pass_by = topic::pass_by(one);
        one.news_at = topic::news_at(one);
    }
    Ok(())
}

pub async fn list(
    State(app): State<App>,
    ws: Ws,
    CurrentUser(user): CurrentUser,
) -> Result<Json<TopicsView>, Refused> {
    let t = ws.key().tenant();
    let since = app.clock.now() - Duration::days(SHOWN_DAYS);
    let view = async {
        let team = Team::of(&app, t).await?;
        let mut topics = store::of_workspace(&app.db, ws.key(), since).await?;
        derive(&app, t, &team, &mut topics).await?;
        let mut members = team.names;
        if !members.iter().any(|m| m.eq_ignore_ascii_case(&user)) {
            members.push(user.clone());
        }
        anyhow::Ok(TopicsView {
            topics,
            members,
            unread: rooms::unread_for(&app, t, &user).await?,
            calls: rooms::calls_for(&app, t, &user).await?,
        })
    };
    view.await.map(Json).map_err(internal)
}

/// `text` trimmed, refused when empty or longer than `max` characters.
pub(super) fn bounded(text: &str, max: usize) -> Result<String, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Err(reason::EMPTY);
    }
    if text.chars().count() > max {
        return Err(reason::TOO_LONG);
    }
    Ok(text.to_owned())
}

/// As [`bounded`], with nothing said as `None`.
pub(super) fn optional(text: Option<&str>, max: usize) -> Result<Option<String>, &'static str> {
    match text.map(str::trim) {
        None | Some("") => Ok(None),
        Some(t) => bounded(t, max).map(Some),
    }
}

/// The options trimmed, without the empty ones and repeats.
pub(super) fn options(given: &[String]) -> Result<Vec<String>, &'static str> {
    let mut out: Vec<String> = Vec::new();
    for o in given {
        if let Some(o) = optional(Some(o), limits::OPTION_MAX_CHARS)?
            && !out.contains(&o)
        {
            out.push(o);
        }
    }
    if out.len() > limits::OPTIONS_MAX {
        return Err(reason::TOO_MANY);
    }
    Ok(out)
}

/// The people the map names for a part, or for both ends of a seam (ADR 0094).
pub(super) fn people_of(map: &SystemMap, part: &str) -> Vec<String> {
    let ends: Vec<&str> = match map.seams.iter().find(|s| s.id == part) {
        Some(s) => vec![s.from.as_str(), s.to.as_str()],
        None => vec![part],
    };
    let mut out: Vec<String> = Vec::new();
    for p in map
        .nodes
        .iter()
        .filter(|n| ends.contains(&n.id.as_str()))
        .flat_map(|n| &n.people)
    {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(p)) {
            out.push(p.clone());
        }
    }
    out
}

fn on_map(map: &SystemMap, id: &str) -> bool {
    map.nodes.iter().any(|n| n.id == id) || map.seams.iter().any(|s| s.id == id)
}

/// The topic a request makes, or why it makes none.
async fn build(
    app: &App,
    ws: &WsKey,
    team: &Team,
    user: &str,
    req: NewTopic,
) -> Result<std::result::Result<Topic, &'static str>> {
    macro_rules! ok {
        ($e:expr) => {
            match $e {
                Ok(v) => v,
                Err(why) => return Ok(Err(why)),
            }
        };
    }
    let text = ok!(bounded(&req.text, limits::TEXT_MAX_CHARS));
    let why = ok!(optional(req.why.as_deref(), limits::WHY_MAX_CHARS));
    let options = ok!(options(&req.options));
    if req.asked_of.len() > limits::PEOPLE_MAX || req.issues.len() > limits::ISSUES_MAX {
        return Ok(Err(reason::TOO_MANY));
    }
    let map = app.map_of(ws).await;
    if let Some(p) = &req.part
        && !map.as_ref().is_some_and(|m| on_map(&m.map, p))
    {
        return Ok(Err(reason::UNKNOWN_PART));
    }
    let about = match req.kind {
        TopicKind::Question => req.issue.is_some() || req.part.is_some(),
        TopicKind::Changes | TopicKind::Review => req.issue.is_some() && req.draft.is_some(),
        TopicKind::Agreement => req.part.as_deref().is_some_and(|p| {
            map.as_ref()
                .is_some_and(|m| m.map.seams.iter().any(|s| s.id == p))
        }),
        TopicKind::Goal => true,
    };
    if !about {
        return Ok(Err(reason::NOT_ABOUT_ANYTHING));
    }
    let newest = plan_drafts::newest_revisions(&app.db, ws.tenant()).await?;
    let mut draft = req.draft;
    let mut owner = None;
    if let (Some(d), Some(issue)) = (&mut draft, &req.issue) {
        let Some((o, rev)) = newest.get(&(issue.clone(), d.branch.clone())) else {
            return Ok(Err(reason::NO_DRAFT));
        };
        if d.rev == 0 || d.rev > *rev {
            return Ok(Err(reason::NO_DRAFT));
        }
        d.section = ok!(optional(d.section.as_deref(), limits::OPTION_MAX_CHARS));
        d.quote = ok!(optional(d.quote.as_deref(), limits::TEXT_MAX_CHARS));
        owner = Some(o.clone());
    }
    // Who it is put to: those named, else those it is plainly for.
    let named = !req.asked_of.is_empty();
    let mut asked_of = match req.kind {
        TopicKind::Goal => vec![],
        // Changes to a draft are its owner's to make, whoever the request names.
        TopicKind::Changes => owner.into_iter().collect(),
        _ if named => req.asked_of,
        _ => {
            let mut people = match (&map, &req.part) {
                (Some(m), Some(p)) => people_of(&m.map, p),
                _ => vec![],
            };
            if req.kind == TopicKind::Agreement {
                people.extend(
                    newest
                        .iter()
                        .filter(|((i, _), _)| req.issues.contains(i))
                        .map(|(_, (o, _))| o.clone()),
                );
            }
            people.retain(|p| team.has(p));
            people
        }
    };
    if named && asked_of.iter().any(|p| !team.has(p)) {
        return Ok(Err(reason::NOT_A_MEMBER));
    }
    // Whoever writes an agreement holds to it as well.
    if req.kind == TopicKind::Agreement {
        asked_of.push(user.to_owned());
    }
    if asked_of.is_empty() && req.kind != TopicKind::Goal {
        asked_of.push(user.to_owned());
    }
    let mut seen = HashSet::new();
    asked_of.retain(|p| seen.insert(p.to_ascii_lowercase()));
    let now = app.clock.now();
    let agreed = match req.kind {
        TopicKind::Agreement => vec![user.to_owned()],
        _ => vec![],
    };
    // An agreement nobody else is party to is reached when it is written.
    let settled = req.kind == TopicKind::Agreement && asked_of.len() == 1;
    Ok(Ok(Topic {
        id: req.id,
        kind: req.kind,
        text,
        why,
        options: if req.kind == TopicKind::Question {
            options
        } else {
            vec![]
        },
        issue: match req.kind {
            TopicKind::Goal | TopicKind::Agreement => None,
            _ => req.issue,
        },
        issues: match req.kind {
            TopicKind::Goal | TopicKind::Agreement => req.issues,
            _ => vec![],
        },
        draft: match req.kind {
            TopicKind::Changes | TopicKind::Review => draft,
            _ => None,
        },
        part: req.part,
        asked_by: user.to_owned(),
        launch_id: None,
        asked_of,
        agreed,
        at: now,
        state: if settled {
            TopicState::Settled
        } else {
            TopicState::Open
        },
        outcome: settled.then(|| TopicOutcome {
            option: None,
            text: None,
            by: user.to_owned(),
            at: now,
        }),
        passed_at: None,
        passed_rev: None,
        made_at: None,
        waits_for: vec![],
        pass_by: None,
        to_check: false,
        replies: vec![],
        seen_at: None,
        news_at: None,
    }))
}

pub async fn raise(
    State(app): State<App>,
    ws: Ws,
    CurrentUser(user): CurrentUser,
    Json(req): Json<NewTopic>,
) -> Result<(StatusCode, Json<Topic>), Refused> {
    let t = ws.key().tenant();
    let refuse = |status: StatusCode, why: &str| {
        app.reject_in(t, routes::TOPICS, why, &user);
        (status, Json(json!({ "reason": why })))
    };
    let team = Team::of(&app, t).await.map_err(internal)?;
    let made = match build(&app, ws.key(), &team, &user, req)
        .await
        .map_err(internal)?
    {
        Ok(t) => t,
        Err(why) => return Err(refuse(StatusCode::UNPROCESSABLE_ENTITY, why)),
    };
    let new = store::insert(&app.db, ws.key(), &made)
        .await
        .map_err(internal)?;
    let stored = store::get(&app.db, ws.key(), made.id)
        .await
        .map_err(internal)?;
    // A retry of the same request answers the topic it raised; an id used for anything else is
    // refused. An agreement may have been reworded since.
    let same = |s: &Topic| {
        s.kind == made.kind
            && s.asked_by.eq_ignore_ascii_case(&user)
            && (s.text == made.text || s.kind == TopicKind::Agreement)
    };
    let Some(mut one) = stored.filter(same) else {
        return Err(refuse(StatusCode::CONFLICT, reason::ID_REUSED));
    };
    if new {
        acts::told(&app, t, &one, "raise", &user);
    }
    derive(&app, t, &team, std::slice::from_mut(&mut one))
        .await
        .map_err(internal)?;
    Ok((
        if new {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(one),
    ))
}

pub async fn act(
    State(app): State<App>,
    ws: Ws,
    CurrentUser(user): CurrentUser,
    Path(params): Path<std::collections::HashMap<String, String>>,
    Json(req): Json<TopicAct>,
) -> Result<Json<TopicActed>, Refused> {
    let t = ws.key().tenant();
    let refuse = |status: StatusCode, why: &str| {
        app.reject_in(t, routes::TOPIC, why, &user);
        (status, Json(json!({ "reason": why })))
    };
    let id: Option<Uuid> = params.get("topic_id").and_then(|p| p.parse().ok());
    let found = match id {
        Some(id) => store::get(&app.db, ws.key(), id).await.map_err(internal)?,
        None => None,
    };
    let Some(mut one) = found else {
        return Err(refuse(StatusCode::NOT_FOUND, reason::UNKNOWN_TOPIC));
    };
    let team = Team::of(&app, t).await.map_err(internal)?;
    derive(&app, t, &team, std::slice::from_mut(&mut one))
        .await
        .map_err(internal)?;
    if let Some(why) = topic::act_refusal(&one, &req, &user) {
        let status = match why {
            reason::NOT_YOURS => StatusCode::FORBIDDEN,
            reason::WRONG_KIND => StatusCode::UNPROCESSABLE_ENTITY,
            _ => StatusCode::CONFLICT,
        };
        return Err(refuse(status, why));
    }
    let delivered = match acts::apply(&app, ws.key(), &team, &one, &req, &user)
        .await
        .map_err(internal)?
    {
        Ok(d) => d,
        Err(why) => {
            let status = match why {
                reason::CLOSED | reason::REWORDED | reason::NOTHING_TO_PASS => StatusCode::CONFLICT,
                _ => StatusCode::UNPROCESSABLE_ENTITY,
            };
            return Err(refuse(status, why));
        }
    };
    // Whoever raised it and does something with it has read what was there; `Seen` says itself
    // how far.
    let raised = one.asked_by.eq_ignore_ascii_case(&user);
    if let Some(at) = one
        .news_at
        .filter(|_| raised && !matches!(req, TopicAct::Seen { .. }))
    {
        store::seen(&app.db, t, one.id, at)
            .await
            .map_err(internal)?;
    }
    acts::told(&app, t, &one, req.name(), &user);
    let mut now = store::get(&app.db, ws.key(), one.id)
        .await
        .map_err(internal)?
        .ok_or_else(|| internal(anyhow::anyhow!("topic row vanished")))?;
    derive(&app, t, &team, std::slice::from_mut(&mut now))
        .await
        .map_err(internal)?;
    Ok(Json(TopicActed {
        topic: now,
        delivered,
    }))
}
