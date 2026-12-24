//! What a room holds for one person (ADR 0093): how far they have read, what is new since, and
//! who asks for their agent. Table `room_reads`, and what others read of the issue's own room.

use super::store;
use crate::auth::CurrentUser;
use crate::kernel::db::{parse_ts, ts};
use crate::kernel::state::App;
use crate::kernel::tenancy::TenantId;
use crate::plan_drafts;
use anyhow::Result;
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use chrono::{DateTime, Duration, Utc};
use rubato_protocol::room::ISSUE_ROOM;
use rubato_protocol::{IssueRef, RoomKey, SessionStatus, UnreadRoom, WaitingCall, WebResource};
use sqlx::Row;
use std::collections::HashMap;

/// The newest messages read for a launched agent; `TeamContext` cuts them by characters too.
const TALK_MAX: i64 = 200;

/// Messages older than this are no news to anyone.
const NEWS_DAYS: i64 = 30;

/// `login` has read `room` up to `at`, and with it every other room of the issue: its own, which
/// is shown first, and those of branches it was worked on before, which no view opens any more.
pub(super) async fn mark(
    app: &App,
    t: &TenantId,
    login: &str,
    room: &RoomKey,
    at: DateTime<Utc>,
) -> Result<()> {
    let mut branches: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT branch FROM room_messages WHERE tenant_id = ? AND repo = ? AND number = ?",
    )
    .bind(t.as_str())
    .bind(&room.repo)
    .bind(room.number as i64)
    .fetch_all(&app.db)
    .await?;
    for b in [room.branch.as_str(), ISSUE_ROOM] {
        if !branches.iter().any(|x| x == b) {
            branches.push(b.to_owned());
        }
    }
    for branch in &branches {
        sqlx::query(
            "INSERT INTO room_reads (tenant_id, login, repo, number, branch, read_at) VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT(tenant_id, login, repo, number, branch) DO UPDATE SET read_at = excluded.read_at",
        )
        .bind(t.as_str())
        .bind(login)
        .bind(&room.repo)
        .bind(room.number as i64)
        .bind(branch)
        .bind(ts(at))
        .execute(&app.db)
        .await?;
    }
    Ok(())
}

/// `POST /api/room/read`: the person has the room open. Tells browsers only when it settled
/// something unread, so an open room does not make every page fetch.
pub async fn read(
    State(app): State<App>,
    CurrentUser(user): CurrentUser,
    Json(key): Json<RoomKey>,
) -> StatusCode {
    let done = async {
        let t = app.repo_tenant(&key.repo)?;
        let had = unread_for(&app, &t, &user)
            .await?
            .iter()
            .any(|u| u.room.repo == key.repo && u.room.number == key.number);
        mark(&app, &t, &user, &key, app.clock.now()).await?;
        if had {
            app.notify_resource(&t, WebResource::Topics);
        }
        anyhow::Ok(())
    };
    match done.await {
        Ok(()) => StatusCode::NO_CONTENT,
        Err(e) => crate::kernel::http::internal("rooms", format!("{e:#}")),
    }
}

/// The rooms `login` takes part in (they have written there, or the draft is theirs) with
/// messages from others since they last read. Rubato's own notices are not news.
pub async fn unread_for(app: &App, t: &TenantId, login: &str) -> Result<Vec<UnreadRoom>> {
    let since = app.clock.now() - Duration::days(NEWS_DAYS);
    let key = |r: &sqlx::sqlite::SqliteRow| RoomKey {
        repo: r.get("repo"),
        number: r.get::<i64, _>("number") as u64,
        branch: r.get("branch"),
    };
    let is_me = |who: &str| who.eq_ignore_ascii_case(login);
    let read: HashMap<RoomKey, DateTime<Utc>> = sqlx::query(
        "SELECT repo, number, branch, read_at FROM room_reads WHERE tenant_id = ? AND login = ?",
    )
    .bind(t.as_str())
    .bind(login)
    .fetch_all(&app.db)
    .await?
    .iter()
    .map(|r| (key(r), parse_ts(&r.get::<String, _>("read_at"))))
    .collect();
    let mine: std::collections::HashSet<RoomKey> = plan_drafts::newest_revisions(&app.db, t)
        .await?
        .into_iter()
        .filter(|(_, (owner, _))| is_me(owner))
        .map(|((i, branch), _)| RoomKey {
            repo: i.repo,
            number: i.number,
            branch,
        })
        .collect();
    let rows = sqlx::query(
        "SELECT repo, number, branch, author, at FROM room_messages WHERE tenant_id = ? AND author_kind <> 'system' AND at >= ? ORDER BY at, rowid",
    )
    .bind(t.as_str())
    .bind(ts(since))
    .fetch_all(&app.db)
    .await?;
    let mut rooms: HashMap<RoomKey, (bool, Option<UnreadRoom>)> = HashMap::new();
    for r in &rows {
        let room = key(r);
        let (author, at): (String, _) = (r.get("author"), parse_ts(&r.get::<String, _>("at")));
        let seen = read.get(&room).is_some_and(|s| at <= *s);
        let one = rooms
            .entry(room.clone())
            .or_insert_with(|| (mine.contains(&room), None));
        if is_me(&author) {
            // Writing in a room is taking part in it, and having read it.
            *one = (true, None);
        } else if !seen {
            let u = one.1.get_or_insert_with(|| UnreadRoom {
                room,
                count: 0,
                last_author: String::new(),
                last_at: at,
            });
            u.count += 1;
            u.last_author = author;
            u.last_at = at;
        }
    }
    let mut out: Vec<UnreadRoom> = rooms
        .into_values()
        .filter_map(|(part, u)| u.filter(|_| part))
        // A repository that left the tenant has no room anyone can open.
        .filter(|u| here(app, t, &u.room.repo))
        .collect();
    out.sort_by_key(|u| std::cmp::Reverse(u.last_at));
    Ok(out)
}

fn here(app: &App, t: &TenantId, repo: &str) -> bool {
    app.repo_tenant(repo).is_ok_and(|r| r == *t)
}

/// Requests to call `login`'s agent into a room that they have not answered, oldest first. One
/// whose session has ended has no agent left to call.
pub async fn calls_for(app: &App, t: &TenantId, login: &str) -> Result<Vec<WaitingCall>> {
    let mut out = super::agents::pending_of(&app.db, t, login).await?;
    if !out.is_empty() {
        let sessions = app.latest_sessions();
        out.retain(|c| {
            here(app, t, &c.room.repo)
                && sessions.iter().any(|s| {
                    s.launch_id == Some(c.request.launch_id) && s.status != SessionStatus::Ended
                })
        });
    }
    Ok(out)
}

/// What people said in the issue's own room before `until`, oldest first: what a session
/// launched then was started on (ADR 0093).
pub async fn talk_before_plan(
    app: &App,
    t: &TenantId,
    issue: &IssueRef,
    until: DateTime<Utc>,
) -> Result<Vec<(String, String)>> {
    let room = RoomKey {
        repo: issue.repo.clone(),
        number: issue.number,
        branch: ISSUE_ROOM.to_owned(),
    };
    store::said_before(&app.db, t, &room, until, TALK_MAX).await
}
