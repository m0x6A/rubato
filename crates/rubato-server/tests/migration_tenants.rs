//! Plan 345 (design §8, §11.3): the migrations that give tenant-owned tables their `tenant_id`.
//! From a database as it was before them, every row lands in tenant `default`, nothing is lost,
//! and no column keeps a default: an insert that forgets the tenant fails instead of landing in
//! the first team's tenant.

use sqlx::{Row, SqlitePool};
use std::borrow::Cow;

async fn at(version: i64) -> (SqlitePool, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}/m.db?mode=rwc", tmp.path().display());
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .unwrap();
    let mut m = sqlx::migrate!("./migrations");
    m.migrations = Cow::Owned(
        m.migrations
            .iter()
            .filter(|x| x.version <= version)
            .cloned()
            .collect(),
    );
    m.run(&pool).await.unwrap();
    (pool, tmp)
}

const T: &str = "2026-11-15T08:00:00+00:00";

/// One table of migration 0034: its name, the insert that fills it at 0033 (two workspaces where
/// the key allows), and an insert after the migration that leaves `tenant_id` out.
struct Table {
    name: &'static str,
    before: String,
    rows: i64,
    without_tenant: String,
}

fn workspace_tables() -> Vec<Table> {
    let t = |name: &'static str, before: String, rows: i64, without_tenant: String| Table {
        name,
        before,
        rows,
        without_tenant,
    };
    vec![
        t(
            "workspace_settings",
            format!("INSERT INTO workspace_settings (workspace_id, position, revision, map_repo, map_path, map_ref, updated_by, updated_at) VALUES ('default', 0, 3, 'a/b', 'm.yml', 'main', 'u', '{T}'), ('shop', 1, 1, 'a/c', 'm.yml', 'main', 'u', '{T}')"),
            2,
            format!("INSERT INTO workspace_settings (workspace_id, position, map_repo, map_path, updated_by, updated_at) VALUES ('new', 9, 'a/d', 'm.yml', 'u', '{T}')"),
        ),
        t(
            "map_layout",
            format!("INSERT INTO map_layout (workspace_id, node_id, x, y, updated_by, updated_at) VALUES ('default', 'web', 1.5, -2, 'u', '{T}'), ('shop', 'web', 3, 4, 'u', '{T}')"),
            2,
            format!("INSERT INTO map_layout (workspace_id, node_id, x, y, updated_by, updated_at) VALUES ('new', 'web', 1, 1, 'u', '{T}')"),
        ),
        t(
            "map_layout_grouped",
            format!("INSERT INTO map_layout_grouped (workspace_id, kind, id, x, y, updated_by, updated_at) VALUES ('default', 'part', 'web', 1, 2, 'u', '{T}'), ('default', 'box', 'a/b', 3, 4, 'u', '{T}')"),
            2,
            format!("INSERT INTO map_layout_grouped (workspace_id, kind, id, x, y, updated_by, updated_at) VALUES ('new', 'part', 'web', 1, 1, 'u', '{T}')"),
        ),
        t(
            "map_cache",
            format!("INSERT INTO map_cache (workspace_id, version, yaml, loaded_at) VALUES ('default', 'sha', 'name: x', '{T}'), ('shop', 'sha2', 'name: y', '{T}')"),
            2,
            format!("INSERT INTO map_cache (workspace_id, version, yaml, loaded_at) VALUES ('new', 's', 'y', '{T}')"),
        ),
        t(
            "map_proposal",
            format!("INSERT INTO map_proposal (workspace_id, branch, base_sha, file_hash, last_seq, state, state_since, proposed_by) VALUES ('default', 'b', 's', 'h', 1, 'proposed', '{T}', 'u')"),
            1,
            format!("INSERT INTO map_proposal (workspace_id, branch, base_sha, file_hash, last_seq, state, state_since, proposed_by) VALUES ('new', 'b', 's', 'h', 1, 'opening', '{T}', 'u')"),
        ),
        t(
            "map_draft_ops",
            format!("INSERT INTO map_draft_ops (op_id, op, author, created_at, workspace_id) VALUES ('o1', '{{}}', 'u', '{T}', 'default'), ('o2', '{{}}', 'u', '{T}', 'shop')"),
            2,
            format!("INSERT INTO map_draft_ops (op_id, op, author, created_at, workspace_id) VALUES ('o9', '{{}}', 'u', '{T}', 'new')"),
        ),
        t(
            "pins",
            format!("INSERT INTO pins (workspace_id, repo, number, kind, target, pinned_by, pinned_at) VALUES ('default', 'a/b', 1, 'node', 'x', 'u', '{T}'), ('shop', 'a/b', 1, 'node', 'x', 'u', '{T}')"),
            2,
            format!("INSERT INTO pins (workspace_id, repo, number, kind, target, pinned_by, pinned_at) VALUES ('new', 'a/b', 2, 'node', 'x', 'u', '{T}')"),
        ),
        t(
            "map_line_pins",
            format!("INSERT INTO map_line_pins (workspace_id, repo, number, kind, target, outcome, applied_at) VALUES ('default', 'a/b', 3, 'node', 'x', 'pinned', '{T}')"),
            1,
            format!("INSERT INTO map_line_pins (workspace_id, repo, number, kind, target, outcome, applied_at) VALUES ('new', 'a/b', 4, 'node', 'x', 'pinned', '{T}')"),
        ),
        t(
            "issue_creations",
            format!("INSERT INTO issue_creations (request_id, repo, kind, target, title, created_by, created_at, state, updated_at, workspace_id) VALUES ('r1', 'a/b', 'node', 'x', 't', 'u', '{T}', 'opening', '{T}', 'shop')"),
            1,
            format!("INSERT INTO issue_creations (request_id, repo, kind, target, title, created_by, created_at, state, updated_at, workspace_id) VALUES ('r9', 'a/b', 'node', 'x', 't', 'u', '{T}', 'opening', '{T}', 'new')"),
        ),
        t(
            "issue_suggestions",
            "INSERT INTO issue_suggestions (workspace_id, repo, number, suggestion) VALUES ('default', 'a/b', 9, '{}'), ('shop', 'a/b', 9, '{}')".to_owned(),
            2,
            "INSERT INTO issue_suggestions (workspace_id, repo, number, suggestion) VALUES ('new', 'a/b', 8, '{}')".to_owned(),
        ),
        t(
            "traffic_dismissals",
            format!("INSERT INTO traffic_dismissals (workspace_id, target_key, author, created_at) VALUES ('default', 'k1', 'u', '{T}'), ('shop', 'k1', 'u', '{T}')"),
            2,
            format!("INSERT INTO traffic_dismissals (workspace_id, target_key, author, created_at) VALUES ('new', 'k9', 'u', '{T}')"),
        ),
    ]
}

/// Check the tables of one migration: rows kept, all in `default`, the column required and
/// without a default, and an insert that leaves it out refused.
async fn check(pool: &SqlitePool, tables: &[Table]) {
    for t in tables {
        let (n, in_default): (i64, i64) = sqlx::query_as(&format!(
            "SELECT COUNT(*), COALESCE(SUM(tenant_id = 'default'), 0) FROM {}",
            t.name
        ))
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(n, t.rows, "{}: every row is kept", t.name);
        assert_eq!(
            in_default, t.rows,
            "{}: every row is in tenant default",
            t.name
        );
        let col = sqlx::query(&format!("PRAGMA table_info({})", t.name))
            .fetch_all(pool)
            .await
            .unwrap()
            .into_iter()
            .find(|r| r.get::<String, _>("name") == "tenant_id")
            .unwrap_or_else(|| panic!("{} has no tenant_id", t.name));
        assert_eq!(col.get::<i64, _>("notnull"), 1, "{}: required", t.name);
        assert_eq!(
            col.get::<Option<String>, _>("dflt_value"),
            None,
            "{}: no default, so a forgotten tenant fails",
            t.name
        );
        let e = sqlx::query(&t.without_tenant)
            .execute(pool)
            .await
            .expect_err(t.name)
            .to_string();
        assert!(e.contains("tenant_id"), "{}: {e}", t.name);
    }
}

#[tokio::test]
async fn workspace_rows_land_in_tenant_default_and_the_column_has_no_default() {
    let (pool, _tmp) = at(33).await;
    let tables = workspace_tables();
    for t in &tables {
        sqlx::query(&t.before)
            .execute(&pool)
            .await
            .unwrap_or_else(|e| panic!("{}: {e}", t.name));
    }
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();
    check(&pool, &tables).await;

    // What the rows said is unchanged: a settings revision, a draft op's sequence number.
    let rev: i64 = sqlx::query_scalar(
        "SELECT revision FROM workspace_settings WHERE tenant_id = 'default' AND workspace_id = 'default'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(rev, 3);
    let seqs: Vec<i64> = sqlx::query_scalar("SELECT seq FROM map_draft_ops ORDER BY seq")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(seqs, [1, 2]);
    // The same workspace id in another tenant is another row, not a conflict.
    sqlx::query(&format!("INSERT INTO pins (tenant_id, workspace_id, repo, number, kind, target, pinned_by, pinned_at) VALUES ('acme', 'default', 'a/b', 1, 'node', 'x', 'u', '{T}')"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(&format!("INSERT INTO workspace_settings (tenant_id, workspace_id, position, map_repo, map_path, updated_by, updated_at) VALUES ('acme', 'default', 0, 'acme/map', 'm.yml', 'u', '{T}')"))
        .execute(&pool)
        .await
        .unwrap();
    println!("checked {} tables of migration 0034", tables.len());
}

/// An insert of one row into `table` as its columns stand now, leaving `tenant_id` out: text
/// columns get `text`, numbers `n`. Enough for tables whose only constraints are their keys.
async fn insert_of(pool: &SqlitePool, table: &str, text: &str, n: i64) -> String {
    let cols: Vec<(String, String)> = sqlx::query(&format!("PRAGMA table_info({table})"))
        .fetch_all(pool)
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.get::<String, _>("name"), r.get::<String, _>("type")))
        .filter(|(name, _)| name != "tenant_id")
        .collect();
    let values: Vec<String> = cols
        .iter()
        .map(|(name, ty)| match (table, name.as_str()) {
            // The one CHECK among these tables.
            ("pr_merges", "state") => "'opening'".to_owned(),
            _ if ty.eq_ignore_ascii_case("TEXT") => format!("'{text}'"),
            _ => n.to_string(),
        })
        .collect();
    format!(
        "INSERT INTO {table} ({}) VALUES ({})",
        cols.iter()
            .map(|(c, _)| c.as_str())
            .collect::<Vec<_>>()
            .join(", "),
        values.join(", ")
    )
}

/// Tables created after migrations 0034–0036 with `tenant_id` first in their key from the start.
const BORN_SCOPED: [&str; 6] = [
    "issue_comments_sent",
    "room_reads",
    "topic_agrees",
    "topic_issues",
    "topic_replies",
    "topics",
];

/// The Repo-fact tables of migration 0035 (design §3.1).
const REPO_FACT_TABLES: [&str; 22] = [
    "open_issues",
    "backlog_repos",
    "uncovered_repos",
    "pull_requests",
    "decisions",
    "issue_meta",
    "plan_signals",
    "repo_pulls",
    "repo_pulls_status",
    "plans",
    "plan_approvals",
    "rubato_approvals",
    "plan_links",
    "plan_drafts",
    "plan_draft_revisions",
    "pr_merges",
    "room_messages",
    "room_agents",
    "room_requests",
    "spend_sessions",
    "spend_points",
    "session_log_entries",
];

#[tokio::test]
async fn repo_fact_rows_land_in_tenant_default_and_the_column_has_no_default() {
    let (pool, _tmp) = at(34).await;
    for t in REPO_FACT_TABLES {
        let sql = insert_of(&pool, t, "a/b", 1).await;
        sqlx::query(&sql)
            .execute(&pool)
            .await
            .unwrap_or_else(|e| panic!("{t}: {e}: {sql}"));
    }
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();
    let mut tables = Vec::new();
    for t in REPO_FACT_TABLES {
        tables.push(Table {
            name: t,
            before: String::new(),
            rows: 1,
            without_tenant: insert_of(&pool, t, "c/d", 2).await,
        });
    }
    check(&pool, &tables).await;
    // A repository's facts in another tenant are other rows, not a conflict on the old keys.
    for t in ["plans", "issue_meta", "open_issues", "pull_requests"] {
        let sql = insert_of(&pool, t, "a/b", 1)
            .await
            .replacen(&format!("INTO {t} ("), &format!("INTO {t} (tenant_id, "), 1)
            .replacen("VALUES (", "VALUES ('acme', ", 1);
        sqlx::query(&sql)
            .execute(&pool)
            .await
            .unwrap_or_else(|e| panic!("{t}: {e}"));
    }
    println!("checked {} tables of migration 0035", tables.len());
}

/// The Launch tables of migration 0036 (design §3.1).
const LAUNCH_TABLES: [&str; 6] = [
    "launches",
    "companion_queue",
    "session_messages",
    "agent_reports",
    "fleet_requests",
    "cap_hits",
];

#[tokio::test]
async fn launch_rows_land_in_tenant_default_and_the_column_has_no_default() {
    let (pool, _tmp) = at(35).await;
    for t in LAUNCH_TABLES {
        let sql = insert_of(&pool, t, "a/b", 1).await;
        sqlx::query(&sql)
            .execute(&pool)
            .await
            .unwrap_or_else(|e| panic!("{t}: {e}: {sql}"));
    }
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();
    let mut tables = Vec::new();
    for t in LAUNCH_TABLES {
        tables.push(Table {
            name: t,
            before: String::new(),
            rows: 1,
            without_tenant: insert_of(&pool, t, "c/d", 2).await,
        });
    }
    check(&pool, &tables).await;
    // A launch names its workspace: the column lost the default it had since workspaces.
    let ws = sqlx::query("PRAGMA table_info(launches)")
        .fetch_all(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.get::<String, _>("name") == "workspace_id")
        .unwrap();
    assert_eq!(ws.get::<Option<String>, _>("dflt_value"), None);
    println!("checked {} tables of migration 0036", tables.len());
}

/// Every table that has a `tenant_id` column after all migrations, and no other, is one of the
/// lists above or a tenancy table: a table added later joins a list or fails here.
#[tokio::test]
async fn every_tenant_owned_table_is_covered_by_a_migration_test() {
    let (pool, _tmp) = at(i64::MAX).await;
    let names: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .fetch_all(&pool)
            .await
            .unwrap();
    let mut with_tenant = Vec::new();
    for n in &names {
        let has: i64 = sqlx::query_scalar(&format!(
            "SELECT COUNT(*) FROM pragma_table_info('{n}') WHERE name = 'tenant_id'"
        ))
        .fetch_one(&pool)
        .await
        .unwrap();
        if has > 0 {
            with_tenant.push(n.clone());
        }
    }
    let mut covered: Vec<String> = workspace_tables()
        .iter()
        .map(|t| t.name.to_owned())
        .chain(REPO_FACT_TABLES.iter().map(|t| (*t).to_owned()))
        .chain(LAUNCH_TABLES.iter().map(|t| (*t).to_owned()))
        .chain(["tenant_installations", "tenant_members", "tenant_repos"].map(String::from))
        .chain(BORN_SCOPED.iter().map(|t| (*t).to_owned()))
        .collect();
    // A table created after the tenant migrations has no rows to carry over: it is covered when
    // its key starts with the tenant, so no row of one tenant can stand for another's.
    for t in BORN_SCOPED {
        let first: String = sqlx::query_scalar(&format!(
            "SELECT name FROM pragma_table_info('{t}') WHERE pk = 1"
        ))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            first, "tenant_id",
            "{t}: its primary key must start with tenant_id"
        );
    }
    covered.sort();
    with_tenant.sort();
    assert_eq!(with_tenant, covered);
    println!("checked {} tables with a tenant", covered.len());
}
