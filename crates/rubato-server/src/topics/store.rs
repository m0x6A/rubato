//! Tables `topics`, `topic_issues`, `topic_agrees` and `topic_replies`.

use crate::kernel::db::{parse_ts, ts};
use crate::kernel::tenancy::{TenantId, WsKey};
use anyhow::{Result, anyhow};
use chrono::{DateTime, Utc};
use rubato_protocol::{
    IssueRef, Topic, TopicDraft, TopicKind, TopicOutcome, TopicReply, TopicState,
};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};
use std::collections::HashMap;
use uuid::Uuid;

/// The row alone: its issues, agreements and replies are filled by [`fill`].
fn topic(r: &SqliteRow) -> Result<Topic> {
    let (kind, state): (String, String) = (r.get("kind"), r.get("state"));
    let issue = match (
        r.get::<Option<String>, _>("repo"),
        r.get::<Option<i64>, _>("number"),
    ) {
        (Some(repo), Some(n)) => Some(IssueRef::new(repo, n as u64)),
        _ => None,
    };
    let draft = match (
        r.get::<Option<String>, _>("branch"),
        r.get::<Option<i64>, _>("rev"),
    ) {
        (Some(branch), Some(rev)) => Some(TopicDraft {
            branch,
            rev: rev as u32,
            section: r.get("section"),
            quote: r.get("quote"),
        }),
        _ => None,
    };
    let outcome = match (
        r.get::<Option<String>, _>("outcome_by"),
        r.get::<Option<String>, _>("outcome_at"),
    ) {
        (Some(by), Some(at)) => Some(TopicOutcome {
            option: r.get("outcome_option"),
            text: r.get("outcome_text"),
            by,
            at: parse_ts(&at),
        }),
        _ => None,
    };
    Ok(Topic {
        id: r.get::<String, _>("id").parse()?,
        kind: TopicKind::parse(&kind).ok_or_else(|| anyhow!("unknown topic kind {kind:?}"))?,
        text: r.get("text"),
        why: r.get("why"),
        options: serde_json::from_str(&r.get::<String, _>("options"))?,
        issue,
        issues: vec![],
        draft,
        part: r.get("part"),
        asked_by: r.get("asked_by"),
        launch_id: r
            .get::<Option<String>, _>("launch_id")
            .map(|l| l.parse())
            .transpose()?,
        asked_of: serde_json::from_str(&r.get::<String, _>("asked_of"))?,
        agreed: vec![],
        at: parse_ts(&r.get::<String, _>("at")),
        state: TopicState::parse(&state).ok_or_else(|| anyhow!("unknown topic state {state:?}"))?,
        outcome,
        passed_at: r
            .get::<Option<String>, _>("passed_at")
            .map(|p| parse_ts(&p)),
        passed_rev: r.get::<Option<i64>, _>("passed_rev").map(|n| n as u32),
        made_at: r.get::<Option<String>, _>("made_at").map(|p| parse_ts(&p)),
        waits_for: vec![],
        pass_by: None,
        to_check: false,
        replies: vec![],
        seen_at: r.get::<Option<String>, _>("seen_at").map(|p| parse_ts(&p)),
        news_at: None,
    })
}

/// Give each topic its issues, who agreed, and its replies, oldest first.
async fn fill(db: &SqlitePool, t: &TenantId, topics: &mut [Topic]) -> Result<()> {
    if topics.is_empty() {
        return Ok(());
    }
    let at: HashMap<String, usize> = topics
        .iter()
        .enumerate()
        .map(|(i, t)| (t.id.to_string(), i))
        .collect();
    let ids = serde_json::to_string(&at.keys().collect::<Vec<_>>())?;
    for r in sqlx::query(
        "SELECT topic_id, repo, number FROM topic_issues WHERE tenant_id = ? AND topic_id IN (SELECT value FROM json_each(?)) ORDER BY repo, number",
    )
    .bind(t.as_str())
    .bind(&ids)
    .fetch_all(db)
    .await?
    {
        if let Some(i) = at.get(&r.get::<String, _>("topic_id")) {
            topics[*i].issues.push(IssueRef::new(
                r.get::<String, _>("repo"),
                r.get::<i64, _>("number") as u64,
            ));
        }
    }
    for r in sqlx::query(
        "SELECT topic_id, login FROM topic_agrees WHERE tenant_id = ? AND topic_id IN (SELECT value FROM json_each(?)) ORDER BY at, login",
    )
    .bind(t.as_str())
    .bind(&ids)
    .fetch_all(db)
    .await?
    {
        if let Some(i) = at.get(&r.get::<String, _>("topic_id")) {
            topics[*i].agreed.push(r.get("login"));
        }
    }
    for r in sqlx::query(
        "SELECT topic_id, id, author, text, at FROM topic_replies WHERE tenant_id = ? AND topic_id IN (SELECT value FROM json_each(?)) ORDER BY at, rowid",
    )
    .bind(t.as_str())
    .bind(&ids)
    .fetch_all(db)
    .await?
    {
        if let Some(i) = at.get(&r.get::<String, _>("topic_id")) {
            topics[*i].replies.push(TopicReply {
                id: r.get::<String, _>("id").parse()?,
                author: r.get("author"),
                text: r.get("text"),
                at: parse_ts(&r.get::<String, _>("at")),
            });
        }
    }
    Ok(())
}

/// A workspace's open topics, and those raised or ended since `since`, newest first: an answer
/// to an old question is as new as the answer.
pub async fn of_workspace(db: &SqlitePool, ws: &WsKey, since: DateTime<Utc>) -> Result<Vec<Topic>> {
    let rows = sqlx::query(
        "SELECT * FROM topics WHERE tenant_id = ? AND workspace_id = ? AND (state = 'open' OR COALESCE(outcome_at, at) >= ?) ORDER BY at DESC, rowid DESC",
    )
    .bind(ws.tenant.as_str())
    .bind(ws.ws())
    .bind(ts(since))
    .fetch_all(db)
    .await?;
    let mut out = rows.iter().map(topic).collect::<Result<Vec<_>>>()?;
    fill(db, &ws.tenant, &mut out).await?;
    Ok(out)
}

/// Who put an issue under a goal or an agreement, and when.
#[derive(Debug, Clone)]
pub struct Link {
    pub by: String,
    pub at: DateTime<Utc>,
}

/// The workspace's topics about `issue` that were not taken back, newest first: those raised on
/// it, and those it was put under, with the [`Link`].
pub async fn of_issue(
    db: &SqlitePool,
    ws: &WsKey,
    issue: &IssueRef,
) -> Result<Vec<(Topic, Option<Link>)>> {
    let rows = sqlx::query(
        "SELECT t.*, i.added_by, i.added_at FROM topics t LEFT JOIN topic_issues i ON i.tenant_id = t.tenant_id AND i.topic_id = t.id AND i.repo = ? AND i.number = ? WHERE t.tenant_id = ? AND t.workspace_id = ? AND t.state <> 'withdrawn' AND (i.topic_id IS NOT NULL OR (t.repo = ? AND t.number = ?)) ORDER BY t.at DESC, t.rowid DESC",
    )
    .bind(&issue.repo)
    .bind(issue.number as i64)
    .bind(ws.tenant.as_str())
    .bind(ws.ws())
    .bind(&issue.repo)
    .bind(issue.number as i64)
    .fetch_all(db)
    .await?;
    let links = rows.iter().map(|r| {
        let by: Option<String> = r.get("added_by");
        let at: Option<String> = r.get("added_at");
        by.zip(at).map(|(by, at)| Link {
            by,
            at: parse_ts(&at),
        })
    });
    let links: Vec<_> = links.collect();
    let mut out = rows.iter().map(topic).collect::<Result<Vec<_>>>()?;
    fill(db, &ws.tenant, &mut out).await?;
    Ok(out.into_iter().zip(links).collect())
}

/// One topic of the workspace.
pub async fn get(db: &SqlitePool, ws: &WsKey, id: Uuid) -> Result<Option<Topic>> {
    let row =
        sqlx::query("SELECT * FROM topics WHERE tenant_id = ? AND workspace_id = ? AND id = ?")
            .bind(ws.tenant.as_str())
            .bind(ws.ws())
            .bind(id.to_string())
            .fetch_optional(db)
            .await?;
    let Some(mut one) = row.map(|r| topic(&r)).transpose()? else {
        return Ok(None);
    };
    fill(db, &ws.tenant, std::slice::from_mut(&mut one)).await?;
    Ok(Some(one))
}

/// Every open topic about a draft on `branch` of `issue`, whatever the workspace.
pub async fn open_on_branch(
    db: &SqlitePool,
    t: &TenantId,
    issue: &IssueRef,
    branch: &str,
) -> Result<Vec<Topic>> {
    sqlx::query(
        "SELECT * FROM topics WHERE tenant_id = ? AND repo = ? AND number = ? AND branch = ? AND state = 'open' ORDER BY at",
    )
    .bind(t.as_str())
    .bind(&issue.repo)
    .bind(issue.number as i64)
    .bind(branch)
    .fetch_all(db)
    .await?
    .iter()
    .map(topic)
    .collect()
}

/// Store a topic with its issues and who has agreed already. False when the id is taken.
pub async fn insert(db: &SqlitePool, ws: &WsKey, topic: &Topic) -> Result<bool> {
    let mut tx = db.begin().await?;
    let d = topic.draft.as_ref();
    let o = topic.outcome.as_ref();
    let r = sqlx::query(
        "INSERT OR IGNORE INTO topics (tenant_id, workspace_id, id, kind, text, why, options, repo, number, branch, rev, section, quote, part, asked_by, launch_id, asked_of, at, state, outcome_text, outcome_by, outcome_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(ws.tenant.as_str())
    .bind(ws.ws())
    .bind(topic.id.to_string())
    .bind(topic.kind.name())
    .bind(&topic.text)
    .bind(&topic.why)
    .bind(serde_json::to_string(&topic.options)?)
    .bind(topic.issue.as_ref().map(|i| i.repo.as_str()))
    .bind(topic.issue.as_ref().map(|i| i.number as i64))
    .bind(d.map(|d| d.branch.as_str()))
    .bind(d.map(|d| i64::from(d.rev)))
    .bind(d.and_then(|d| d.section.as_deref()))
    .bind(d.and_then(|d| d.quote.as_deref()))
    .bind(&topic.part)
    .bind(&topic.asked_by)
    .bind(topic.launch_id.map(|l| l.to_string()))
    .bind(serde_json::to_string(&topic.asked_of)?)
    .bind(ts(topic.at))
    .bind(topic.state.name())
    .bind(o.and_then(|o| o.text.as_deref()))
    .bind(o.map(|o| o.by.as_str()))
    .bind(o.map(|o| ts(o.at)))
    .execute(&mut *tx)
    .await?;
    if r.rows_affected() == 0 {
        return Ok(false);
    }
    put_issues(
        &mut tx,
        &ws.tenant,
        topic.id,
        &topic.issues,
        &topic.asked_by,
        topic.at,
    )
    .await?;
    for login in &topic.agreed {
        put_agree(&mut tx, &ws.tenant, topic.id, login, topic.at).await?;
    }
    tx.commit().await?;
    Ok(true)
}

async fn put_issues(
    conn: &mut sqlx::SqliteConnection,
    t: &TenantId,
    id: Uuid,
    issues: &[IssueRef],
    by: &str,
    at: DateTime<Utc>,
) -> Result<()> {
    for i in issues {
        sqlx::query(
            "INSERT OR IGNORE INTO topic_issues (tenant_id, topic_id, repo, number, added_by, added_at) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(t.as_str())
        .bind(id.to_string())
        .bind(&i.repo)
        .bind(i.number as i64)
        .bind(by)
        .bind(ts(at))
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

async fn put_agree(
    conn: &mut sqlx::SqliteConnection,
    t: &TenantId,
    id: Uuid,
    login: &str,
    at: DateTime<Utc>,
) -> Result<()> {
    sqlx::query(
        "INSERT OR IGNORE INTO topic_agrees (tenant_id, topic_id, login, at) VALUES (?, ?, ?, ?)",
    )
    .bind(t.as_str())
    .bind(id.to_string())
    .bind(login)
    .bind(ts(at))
    .execute(conn)
    .await?;
    Ok(())
}

/// The goal's issues are `issues`, put there by `by` now; one that was there already keeps who
/// put it there and when.
pub async fn set_issues(
    db: &SqlitePool,
    t: &TenantId,
    id: Uuid,
    issues: &[IssueRef],
    by: &str,
    at: DateTime<Utc>,
) -> Result<()> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let had =
        sqlx::query("SELECT repo, number FROM topic_issues WHERE tenant_id = ? AND topic_id = ?")
            .bind(t.as_str())
            .bind(id.to_string())
            .fetch_all(&mut *tx)
            .await?;
    for r in had {
        let i = IssueRef::new(r.get::<String, _>("repo"), r.get::<i64, _>("number") as u64);
        if !issues.contains(&i) {
            sqlx::query("DELETE FROM topic_issues WHERE tenant_id = ? AND topic_id = ? AND repo = ? AND number = ?")
                .bind(t.as_str())
                .bind(id.to_string())
                .bind(&i.repo)
                .bind(i.number as i64)
                .execute(&mut *tx)
                .await?;
        }
    }
    put_issues(&mut tx, t, id, issues, by, at).await?;
    tx.commit().await?;
    Ok(())
}

/// Add a reply. A repeat of the same id adds none.
pub async fn reply(db: &SqlitePool, t: &TenantId, topic: Uuid, r: &TopicReply) -> Result<bool> {
    let n = sqlx::query(
        "INSERT OR IGNORE INTO topic_replies (tenant_id, id, topic_id, author, text, at) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(t.as_str())
    .bind(r.id.to_string())
    .bind(topic.to_string())
    .bind(&r.author)
    .bind(&r.text)
    .bind(ts(r.at))
    .execute(db)
    .await?;
    Ok(n.rows_affected() == 1)
}

/// End an open topic. False when someone ended it first: the first outcome stands.
pub async fn close(
    db: &SqlitePool,
    t: &TenantId,
    id: Uuid,
    state: TopicState,
    outcome: &TopicOutcome,
) -> Result<bool> {
    let n = sqlx::query(
        "UPDATE topics SET state = ?, outcome_option = ?, outcome_text = ?, outcome_by = ?, outcome_at = ? WHERE tenant_id = ? AND id = ? AND state = 'open'",
    )
    .bind(state.name())
    .bind(&outcome.option)
    .bind(&outcome.text)
    .bind(&outcome.by)
    .bind(ts(outcome.at))
    .bind(t.as_str())
    .bind(id.to_string())
    .execute(db)
    .await?;
    Ok(n.rows_affected() == 1)
}

/// Everyone still in the team that the agreement was put to has agreed to the words it has now:
/// it is reached, by `last`. In the caller's transaction, so no other wording can slip in.
async fn settle_if_agreed(
    conn: &mut sqlx::SqliteConnection,
    t: &TenantId,
    id: Uuid,
    is_member: impl Fn(&str) -> bool,
    last: &str,
    at: DateTime<Utc>,
) -> Result<bool> {
    let asked: String =
        sqlx::query_scalar("SELECT asked_of FROM topics WHERE tenant_id = ? AND id = ?")
            .bind(t.as_str())
            .bind(id.to_string())
            .fetch_one(&mut *conn)
            .await?;
    let asked: Vec<String> = serde_json::from_str(&asked)?;
    let agreed: Vec<String> =
        sqlx::query_scalar("SELECT login FROM topic_agrees WHERE tenant_id = ? AND topic_id = ?")
            .bind(t.as_str())
            .bind(id.to_string())
            .fetch_all(&mut *conn)
            .await?;
    let left = asked
        .iter()
        .any(|p| is_member(p) && !agreed.iter().any(|a| a.eq_ignore_ascii_case(p)));
    if left {
        return Ok(false);
    }
    let n = sqlx::query("UPDATE topics SET state = 'settled', outcome_by = ?, outcome_at = ? WHERE tenant_id = ? AND id = ? AND state = 'open'")
            .bind(last)
            .bind(ts(at))
            .bind(t.as_str())
            .bind(id.to_string())
            .execute(&mut *conn)
            .await?;
    Ok(n.rows_affected() == 1)
}

/// `login` agrees to `text`, and when nobody is left to, the agreement is reached. False when the
/// wording is no longer that. One transaction, so a reword and an agreement can never cross.
pub async fn agree(
    db: &SqlitePool,
    t: &TenantId,
    id: Uuid,
    login: &str,
    text: &str,
    at: DateTime<Utc>,
    is_member: impl Fn(&str) -> bool,
) -> Result<bool> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let now: Option<String> = sqlx::query_scalar(
        "SELECT text FROM topics WHERE tenant_id = ? AND id = ? AND state = 'open'",
    )
    .bind(t.as_str())
    .bind(id.to_string())
    .fetch_optional(&mut *tx)
    .await?;
    if now.as_deref() != Some(text) {
        return Ok(false);
    }
    put_agree(&mut tx, t, id, login, at).await?;
    settle_if_agreed(&mut tx, t, id, is_member, login, at).await?;
    tx.commit().await?;
    Ok(true)
}

/// New wording for an agreement in place of `from`: open again, agreed by `by` alone. False when
/// the wording is no longer `from`, or the agreement was taken back.
#[allow(clippy::too_many_arguments)]
pub async fn reword(
    db: &SqlitePool,
    t: &TenantId,
    id: Uuid,
    by: &str,
    from: &str,
    text: &str,
    at: DateTime<Utc>,
    is_member: impl Fn(&str) -> bool,
) -> Result<bool> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let n = sqlx::query(
        "UPDATE topics SET text = ?, state = 'open', outcome_option = NULL, outcome_text = NULL, outcome_by = NULL, outcome_at = NULL WHERE tenant_id = ? AND id = ? AND text = ? AND state <> 'withdrawn'",
    )
    .bind(text)
    .bind(t.as_str())
    .bind(id.to_string())
    .bind(from)
    .execute(&mut *tx)
    .await?;
    if n.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query("DELETE FROM topic_agrees WHERE tenant_id = ? AND topic_id = ?")
        .bind(t.as_str())
        .bind(id.to_string())
        .execute(&mut *tx)
        .await?;
    put_agree(&mut tx, t, id, by, at).await?;
    settle_if_agreed(&mut tx, t, id, is_member, by, at).await?;
    tx.commit().await?;
    Ok(true)
}

/// The draft's owner says the changes are made (`at`), or whoever asked says they are not yet
/// (`None`), and then they may be passed on again.
pub async fn made(
    db: &SqlitePool,
    t: &TenantId,
    id: Uuid,
    at: Option<DateTime<Utc>>,
) -> Result<bool> {
    let n = sqlx::query(
        "UPDATE topics SET made_at = ?1, passed_at = CASE WHEN ?1 IS NULL THEN NULL ELSE passed_at END, passed_rev = CASE WHEN ?1 IS NULL THEN NULL ELSE passed_rev END WHERE tenant_id = ?2 AND id = ?3 AND state = 'open'",
    )
        .bind(at.map(ts))
        .bind(t.as_str())
        .bind(id.to_string())
        .execute(db)
        .await?;
    Ok(n.rows_affected() == 1)
}

/// A pass-on that failed on the way did not happen: it can be pressed again.
pub async fn release_pass(db: &SqlitePool, t: &TenantId, id: Uuid) -> Result<()> {
    sqlx::query(
        "UPDATE topics SET passed_at = NULL, passed_rev = NULL WHERE tenant_id = ? AND id = ?",
    )
    .bind(t.as_str())
    .bind(id.to_string())
    .execute(db)
    .await?;
    Ok(())
}

/// Claim passing the topic on, with the draft's newest revision then. False when it was passed
/// already, so two presses send once.
pub async fn claim_pass(
    db: &SqlitePool,
    t: &TenantId,
    id: Uuid,
    rev: Option<u32>,
    at: DateTime<Utc>,
) -> Result<bool> {
    let n = sqlx::query(
        "UPDATE topics SET passed_at = ?, passed_rev = ? WHERE tenant_id = ? AND id = ? AND passed_at IS NULL",
    )
    .bind(ts(at))
    .bind(rev.map(i64::from))
    .bind(t.as_str())
    .bind(id.to_string())
    .execute(db)
    .await?;
    Ok(n.rows_affected() == 1)
}

/// Whoever raised the topic has read it up to `up_to`; never less far than before.
pub async fn seen(db: &SqlitePool, t: &TenantId, id: Uuid, up_to: DateTime<Utc>) -> Result<()> {
    sqlx::query(
        "UPDATE topics SET seen_at = ?1 WHERE tenant_id = ?2 AND id = ?3 AND (seen_at IS NULL OR seen_at < ?1)",
    )
    .bind(ts(up_to))
    .bind(t.as_str())
    .bind(id.to_string())
    .execute(db)
    .await?;
    Ok(())
}

/// Someone left the team, and only `members` are left: an agreement that waited for nobody else
/// is reached, by whoever agreed last. In the removal's own transaction. Returns how many.
pub async fn settle_without(
    conn: &mut sqlx::SqliteConnection,
    t: &TenantId,
    members: &[String],
    at: DateTime<Utc>,
) -> Result<u64> {
    let open: Vec<(String, String)> = sqlx::query_as(
        "SELECT t.id, a.login FROM topics t JOIN topic_agrees a ON a.tenant_id = t.tenant_id AND a.topic_id = t.id WHERE t.tenant_id = ? AND t.kind = 'agreement' AND t.state = 'open' ORDER BY a.at",
    )
    .bind(t.as_str())
    .fetch_all(&mut *conn)
    .await?;
    let last: HashMap<String, String> = open.into_iter().collect();
    let has = |p: &str| members.iter().any(|m| m.eq_ignore_ascii_case(p));
    let mut n = 0;
    for (id, by) in last {
        n += u64::from(settle_if_agreed(&mut *conn, t, id.parse()?, has, &by, at).await?);
    }
    Ok(n)
}

/// Whether the topic is stored, whatever its workspace.
pub async fn exists(db: &SqlitePool, t: &TenantId, id: Uuid) -> Result<bool> {
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM topics WHERE tenant_id = ? AND id = ?")
        .bind(t.as_str())
        .bind(id.to_string())
        .fetch_one(db)
        .await?;
    Ok(n > 0)
}

/// How many questions of one launch's agent are open.
pub async fn open_of_launch(db: &SqlitePool, t: &TenantId, launch: Uuid) -> Result<usize> {
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM topics WHERE tenant_id = ? AND launch_id = ? AND state = 'open'",
    )
    .bind(t.as_str())
    .bind(launch.to_string())
    .fetch_one(db)
    .await?;
    Ok(n as usize)
}

/// Each open question an agent asked: its launch, and when.
pub async fn open_agent_questions(
    db: &SqlitePool,
    t: &TenantId,
) -> Result<Vec<(Uuid, DateTime<Utc>)>> {
    sqlx::query(
        "SELECT launch_id, at FROM topics WHERE tenant_id = ? AND kind = 'question' AND launch_id IS NOT NULL AND state = 'open'",
    )
    .bind(t.as_str())
    .fetch_all(db)
    .await?
    .iter()
    .map(|r| {
        Ok((
            r.get::<String, _>("launch_id").parse()?,
            parse_ts(&r.get::<String, _>("at")),
        ))
    })
    .collect()
}
