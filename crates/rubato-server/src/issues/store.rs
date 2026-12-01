//! Table `issue_comments_sent`: one row per comment a person asked Rubato to post (ADR 0092),
//! keyed by tenant and request id.

use crate::kernel::db::ts;
use crate::kernel::tenancy::TenantId;
use anyhow::Result;
use chrono::{DateTime, Utc};
use rubato_protocol::CommentState;
use sqlx::{Row, SqlitePool};

/// A comment as recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sent {
    pub repo: String,
    pub number: u64,
    pub login: String,
    pub state: CommentState,
    pub url: Option<String>,
}

/// Rows older than this are pruned: an id that old may post again.
pub const KEEP_SECS: i64 = 24 * 3600;

/// Claim `request_id` as `opening`. False when a row with this id exists already in the
/// tenant: only the request that inserted the row may send.
pub async fn claim(
    db: &SqlitePool,
    t: &TenantId,
    request_id: &str,
    repo: &str,
    number: u64,
    login: &str,
    now: DateTime<Utc>,
) -> Result<bool> {
    let r = sqlx::query("INSERT OR IGNORE INTO issue_comments_sent (tenant_id, request_id, repo, number, login, state, created_at) VALUES (?, ?, ?, ?, ?, 'opening', ?)")
        .bind(t.as_str())
        .bind(request_id)
        .bind(repo)
        .bind(number as i64)
        .bind(login)
        .bind(ts(now))
        .execute(db)
        .await?;
    Ok(r.rows_affected() == 1)
}

/// The comment with this request id in the tenant; another tenant's is not found.
pub async fn find(db: &SqlitePool, t: &TenantId, request_id: &str) -> Result<Option<Sent>> {
    Ok(sqlx::query(
        "SELECT repo, number, login, state, comment_url FROM issue_comments_sent WHERE tenant_id = ? AND request_id = ?",
    )
    .bind(t.as_str())
    .bind(request_id)
    .fetch_optional(db)
    .await?
    .map(|r| Sent {
        repo: r.get("repo"),
        number: r.get::<i64, _>("number") as u64,
        login: r.get("login"),
        state: if r.get::<String, _>("state") == "posted" {
            CommentState::Posted
        } else {
            CommentState::Opening
        },
        url: r.get("comment_url"),
    }))
}

/// `opening` → `posted`, with where the comment is.
pub async fn posted(db: &SqlitePool, t: &TenantId, request_id: &str, url: &str) -> Result<()> {
    sqlx::query("UPDATE issue_comments_sent SET state = 'posted', comment_url = ? WHERE tenant_id = ? AND request_id = ? AND state = 'opening'")
        .bind(url)
        .bind(t.as_str())
        .bind(request_id)
        .execute(db)
        .await?;
    Ok(())
}

/// GitHub refused: nothing was posted, so the id may be used again.
pub async fn forget(db: &SqlitePool, t: &TenantId, request_id: &str) -> Result<()> {
    sqlx::query("DELETE FROM issue_comments_sent WHERE tenant_id = ? AND request_id = ? AND state = 'opening'")
        .bind(t.as_str())
        .bind(request_id)
        .execute(db)
        .await?;
    Ok(())
}

/// Delete the rows older than [`KEEP_SECS`], every tenant's. Returns how many.
pub async fn prune(db: &SqlitePool, now: DateTime<Utc>) -> Result<u64> {
    let before = now - chrono::Duration::seconds(KEEP_SECS);
    Ok(sqlx::query(
        "DELETE FROM issue_comments_sent WHERE tenant_id IS NOT NULL AND created_at < ?",
    )
    .bind(ts(before))
    .execute(db)
    .await?
    .rows_affected())
}
