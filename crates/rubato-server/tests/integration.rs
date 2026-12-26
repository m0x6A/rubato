//! The server end to end: pairing, a companion replaying protocol fixtures over the websocket,
//! pins, GitHub rows from a fake, and the derived progress read back. Also the check that no
//! table stores progress.

use futures_util::{SinkExt, StreamExt};
use rubato_protocol::launch::routes as launch_routes;
use rubato_protocol::layout::{MapLayout, Position, routes as layout_routes};
use rubato_protocol::map::routes as map_routes;
use rubato_protocol::map_draft::routes as draft_routes;
use rubato_protocol::pairing::{
    PairPollRequest, PairPollResponse, PairStartRequest, PairStartResponse, routes as pr,
};
use rubato_protocol::pins::routes as pin_routes;
use rubato_protocol::progress::routes as overview_routes;
use rubato_protocol::queue::routes as queue_routes;
use rubato_protocol::web_link::routes as web_routes;
use rubato_protocol::{
    ChecksStatus, CompanionEnvelope, CompanionMessage, Finding, IssueRef, MapRef, Overview,
    PairApproveRequest, PairingInfo, PinRequest, ProgressState, ServerEnvelope, ServerMessage,
};
use rubato_server::kernel::config::Config;
use rubato_server::kernel::db;
use rubato_server::kernel::github::{Comment, FakeGitHub, GitHubApi, IssueInfo, PullInfo};
use rubato_server::kernel::state::{App, AppState};
use rubato_server::{app, map, tasks};
use std::path::PathBuf;
use std::sync::Arc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use uuid::Uuid;

struct Harness {
    url: String,
    app: App,
    github: Arc<FakeGitHub>,
    http: reqwest::Client,
    _tmp: tempfile::TempDir,
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

async fn harness() -> Harness {
    harness_with(|_| {}).await
}

async fn harness_with(configure: impl FnOnce(&mut Config)) -> Harness {
    let tmp = tempfile::tempdir().unwrap();
    let db_url = format!("sqlite://{}/test.db?mode=rwc", tmp.path().display());
    let pool = db::connect(&db_url).await.unwrap();
    let github = Arc::new(FakeGitHub::new());
    let map_yaml = std::fs::read_to_string(repo_root().join("docs/design/rubato-map.yml")).unwrap();
    github.with(|g| {
        g.files.insert(
            (
                "m0x6A/rubato".into(),
                "docs/design/rubato-map.yml".into(),
                "main".into(),
            ),
            map_yaml,
        );
        g.branches.insert(
            "m0x6A/rubato".into(),
            vec![("main".into(), "mapsha1".into())],
        );
    });
    let mut cfg = Config::for_tests(db_url, "m0x6A");
    configure(&mut cfg);
    let app = AppState::new(pool, cfg, github.clone());
    app.set_plan_approvals(Arc::new(rubato_server::approve::PlanApprovals));
    map::reload(&app).await.unwrap();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let router = app::router_before_tenants(app.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    Harness {
        url: format!("http://{addr}"),
        app,
        github,
        http: reqwest::Client::new(),
        _tmp: tmp,
    }
}

impl Harness {
    async fn pair(&self, as_user: &str) -> (Uuid, String) {
        self.pair_as(as_user, Uuid::new_v4()).await
    }

    async fn pair_as(&self, as_user: &str, companion_id: Uuid) -> (Uuid, String) {
        let start: PairStartResponse = self
            .http
            .post(format!("{}{}", self.url, pr::PAIR_START))
            .json(&PairStartRequest {
                companion_id,
                hostname: "h".into(),
                companion_version: "t".into(),
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let pending: PairPollResponse = self
            .http
            .post(format!("{}{}", self.url, pr::PAIR_POLL))
            .json(&PairPollRequest {
                device_code: start.device_code.clone(),
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(pending, PairPollResponse::Pending);
        let approve = self
            .http
            .post(format!("{}{}", self.url, pr::PAIR_APPROVE))
            .header("x-rubato-dev-user", as_user)
            .json(&PairApproveRequest {
                user_code: start.user_code.to_lowercase(),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(approve.status(), 200, "approve as the human");
        let info: PairingInfo = approve.json().await.unwrap();
        assert_eq!(info.user, as_user);
        let approved: PairPollResponse = self
            .http
            .post(format!("{}{}", self.url, pr::PAIR_POLL))
            .json(&PairPollRequest {
                device_code: start.device_code.clone(),
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let PairPollResponse::Approved { token, user } = approved else {
            panic!("{approved:?}")
        };
        assert_eq!(user, as_user);
        // A second poll must not hand the token out again.
        let again: PairPollResponse = self
            .http
            .post(format!("{}{}", self.url, pr::PAIR_POLL))
            .json(&PairPollRequest {
                device_code: start.device_code,
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(again, PairPollResponse::Denied);
        (companion_id, token)
    }

    async fn connect(
        &self,
        token: &str,
    ) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>
    {
        let mut req = format!(
            "ws://{}{}",
            self.url.trim_start_matches("http://"),
            pr::COMPANION_WS
        )
        .into_client_request()
        .unwrap();
        req.headers_mut()
            .insert("authorization", format!("Bearer {token}").parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req)
            .await
            .expect("websocket upgrade");
        ws
    }

    async fn overview(&self, as_user: &str) -> Overview {
        self.http
            .get(format!("{}{}", self.url, overview_routes::OVERVIEW))
            .header("x-rubato-dev-user", as_user)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    fn fixture(name: &str) -> CompanionEnvelope {
        let p = repo_root()
            .join("crates/rubato-protocol/fixtures")
            .join(name);
        let mut env: CompanionEnvelope =
            serde_json::from_str(&std::fs::read_to_string(&p).unwrap())
                .unwrap_or_else(|e| panic!("{name}: {e}"));
        // Sent now: the fixture's own date ages, and past the replay window the server drops
        // the envelope unapplied (#354).
        env.sent_at = chrono::Utc::now();
        env
    }
}

async fn send(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    env: &CompanionEnvelope,
) -> ServerMessage {
    ws.send(Message::Text(serde_json::to_string(env).unwrap().into()))
        .await
        .unwrap();
    let Some(Ok(Message::Text(t))) = ws.next().await else {
        panic!("connection closed")
    };
    let env: ServerEnvelope = serde_json::from_str(&t).unwrap();
    env.message
}

fn with_companion(mut env: CompanionEnvelope, companion_id: Uuid) -> CompanionEnvelope {
    match &mut env.message {
        CompanionMessage::Hello {
            companion_id: c, ..
        } => *c = companion_id,
        CompanionMessage::Heartbeat(h) => h.companion_id = companion_id,
        // Recorded fixtures carry a fixed last_seen; the trust check would render them unknown.
        CompanionMessage::Sessions { sessions } => sessions.iter_mut().for_each(|s| {
            s.companion_id = companion_id;
            s.last_seen = chrono::Utc::now();
        }),
        _ => {}
    }
    env
}

#[tokio::test]
async fn protocol_fixtures_replay_derives_progress() {
    let h = harness().await;
    let (companion_id, token) = h.pair("m0x6A").await;
    let mut ws = h.connect(&token).await;

    let welcome = send(
        &mut ws,
        &with_companion(Harness::fixture("companion_hello.json"), companion_id),
    )
    .await;
    assert!(
        matches!(
            welcome,
            ServerMessage::Welcome {
                protocol_version: 1,
                ..
            }
        ),
        "{welcome:?}"
    );
    assert!(matches!(
        send(
            &mut ws,
            &with_companion(Harness::fixture("companion_heartbeat.json"), companion_id)
        )
        .await,
        ServerMessage::Ack { seq: 2 }
    ));

    // Pin issue 1 to the protocol node, then replay the sessions snapshot: working, no plan → Designing.
    let issue = IssueRef::new("m0x6A/rubato", 1);
    let r = h
        .http
        .post(format!("{}{}", h.url, pin_routes::PINS))
        .json(&PinRequest {
            issue: issue.clone(),
            target: MapRef::node("rubato-protocol"),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    let bad = h
        .http
        .post(format!("{}{}", h.url, pin_routes::PINS))
        .json(&PinRequest {
            issue: issue.clone(),
            target: MapRef::node("rubato-orchestrator"),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 422, "unknown ids are refused");
    assert!(matches!(
        send(
            &mut ws,
            &with_companion(Harness::fixture("companion_sessions.json"), companion_id)
        )
        .await,
        ServerMessage::Ack { .. }
    ));
    let ov = h.overview("m0x6A").await;
    let one = ov
        .issues
        .iter()
        .find(|i| i.issue == issue)
        .expect("issue 1 in overview");
    assert_eq!(
        one.progress.state,
        ProgressState::Designing,
        "{:?}",
        one.progress
    );
    assert_eq!(one.pins, vec![MapRef::node("rubato-protocol")]);
    assert_eq!(
        ov.unpinned_sessions.len(),
        1,
        "the scraped goldilocks pane has no issue"
    );
    assert!(
        ov.companions
            .iter()
            .any(|c| c.companion_id == companion_id && c.connected)
    );

    // A plan on the branch → Building (session still working).
    let plan_md = std::fs::read_to_string(repo_root().join("docs/plans/1.md")).unwrap();
    h.github.with(|g| {
        g.branches
            .get_mut("m0x6A/rubato")
            .unwrap()
            .push(("issue/1-protocol".into(), "sha-1".into()));
        g.files.insert(
            (
                "m0x6A/rubato".into(),
                "docs/plans/1.md".into(),
                "issue/1-protocol".into(),
            ),
            plan_md,
        );
        g.issues.insert(
            ("m0x6A/rubato".into(), 1),
            IssueInfo {
                title: "Task 1: rubato-protocol".into(),
                state: "open".into(),
                url: "https://github.com/m0x6A/rubato/issues/1".into(),
            },
        );
        g.comments.insert(
            ("m0x6A/rubato".into(), 1),
            vec![Comment {
                id: 7,
                author: "m0x6A".into(),
                author_association: "OWNER".into(),
                author_is_bot: false,
                body: "Decision: Keep chrono\n\n## Context\nx\n\n## Chosen\nchrono\n\n## Why\nfine"
                    .into(),
                created_at: chrono::Utc::now(),
                url: "u".into(),
            }],
        );
    });
    tasks::poll_once(&h.app).await.unwrap();
    let ov = h.overview("m0x6A").await;
    let one = ov.issues.iter().find(|i| i.issue == issue).unwrap();
    assert_eq!(one.progress.state, ProgressState::Building);
    assert_eq!(one.title.as_deref(), Some("Task 1: rubato-protocol"));
    assert_eq!(one.decisions.len(), 1);
    assert_eq!(one.decisions[0].title, "Keep chrono");
    assert!(
        one.plan
            .as_ref()
            .is_some_and(|p| p.affected_parts.len() == 1)
    );

    // PR open with green checks → In review; merged → Done.
    h.github.with(|g| {
        g.pulls.insert(
            ("m0x6A/rubato".into(), "issue/1-protocol".into()),
            PullInfo {
                number: 8,
                open: true,
                draft: false,
                head_sha: "sha-1".into(),
                merged_at: None,
                updated_at: chrono::Utc::now(),
                url: "pr".into(),
                base: None,
                title: String::new(),
                author: String::new(),
            },
        );
        g.checks.insert("sha-1".into(), ChecksStatus::Green);
    });
    tasks::poll_once(&h.app).await.unwrap();
    assert_eq!(
        h.overview("m0x6A")
            .await
            .issues
            .iter()
            .find(|i| i.issue == issue)
            .unwrap()
            .progress
            .state,
        ProgressState::InReview
    );
    h.github.with(|g| {
        g.pulls
            .get_mut(&("m0x6A/rubato".into(), "issue/1-protocol".into()))
            .unwrap()
            .merged_at = Some(chrono::Utc::now());
    });
    tasks::poll_once(&h.app).await.unwrap();
    assert_eq!(
        h.overview("m0x6A")
            .await
            .issues
            .iter()
            .find(|i| i.issue == issue)
            .unwrap()
            .progress
            .state,
        ProgressState::Done
    );

    // A cap hit on another, unmerged issue blocks it.
    let two = IssueRef::new("m0x6A/rubato", 2);
    h.http
        .post(format!("{}{}", h.url, pin_routes::PINS))
        .json(&PinRequest {
            issue: two.clone(),
            target: MapRef::seam("plan-check-plan-file"),
        })
        .send()
        .await
        .unwrap();
    // The companion reports a session on #2 first: a cap hit counts only from a companion
    // that runs the issue (#162).
    let mut on_two = with_companion(Harness::fixture("companion_sessions.json"), companion_id);
    on_two.seq = 8;
    if let CompanionMessage::Sessions { sessions } = &mut on_two.message {
        let mut s = sessions[0].clone();
        s.session_id = Some("s-two".into());
        s.issue = Some(two.clone());
        sessions.push(s);
    }
    assert!(matches!(
        send(&mut ws, &on_two).await,
        ServerMessage::Ack { seq: 8 }
    ));
    let mut cap = Harness::fixture("companion_cap_hit.json");
    if let CompanionMessage::CapHit(c) = &mut cap.message {
        c.issue = two.clone();
    }
    cap.seq = 9;
    assert!(matches!(
        send(&mut ws, &cap).await,
        ServerMessage::Ack { .. }
    ));
    assert_eq!(
        h.overview("m0x6A")
            .await
            .issues
            .iter()
            .find(|i| i.issue == two)
            .unwrap()
            .progress
            .state,
        ProgressState::Blocked
    );

    // Replaying an already-seen sequence is acknowledged and not recorded twice.
    let again = send(&mut ws, &cap).await;
    assert!(matches!(again, ServerMessage::Ack { seq: 9 }));
}

#[tokio::test]
async fn findings_show_unknown_ids_and_seam_collisions() {
    let h = harness().await;
    let plan_a = "---\nissue: m0x6A/rubato#21\n---\n## Affected parts\n| Node | Status | What changes | Seams |\n| --- | --- | --- | --- |\n| rubato-server | affected | x | server-github |\n## O-rows\n| Seam | Breaks like | Signal | Panel | Owner |\n| --- | --- | --- | --- | --- |\n| server-github | y | z | p | rubato-server |\n";
    let plan_b = plan_a.replace("#21", "#22").replace(
        "| rubato-server | affected |",
        "| rubato-mystery | affected |",
    );
    h.github.with(|g| {
        let b = g.branches.get_mut("m0x6A/rubato").unwrap();
        b.push(("issue/21-a".into(), "s21".into()));
        b.push(("issue/22-b".into(), "s22".into()));
        g.files.insert(
            (
                "m0x6A/rubato".into(),
                "docs/plans/21.md".into(),
                "issue/21-a".into(),
            ),
            plan_a.to_owned(),
        );
        g.files.insert(
            (
                "m0x6A/rubato".into(),
                "docs/plans/22.md".into(),
                "issue/22-b".into(),
            ),
            plan_b,
        );
    });
    for n in [21, 22] {
        h.http
            .post(format!("{}{}", h.url, pin_routes::PINS))
            .json(&PinRequest {
                issue: IssueRef::new("m0x6A/rubato", n),
                target: MapRef::node("rubato-server"),
            })
            .send()
            .await
            .unwrap();
    }
    tasks::poll_once(&h.app).await.unwrap();
    let ov = h.overview("m0x6A").await;
    assert!(ov.findings.iter().any(|f| matches!(f, Finding::SeamCollision { seam, issues } if seam == "server-github" && issues.len() == 2)), "{:?}", ov.findings);
    assert!(ov.findings.iter().any(|f| matches!(f, Finding::UnknownIds { issue, ids } if issue.number == 22 && ids == &vec!["rubato-mystery".to_string()])), "{:?}", ov.findings);
    assert!(
        ov.issues
            .iter()
            .all(|i| i.progress.state == ProgressState::Designed)
    );
}

fn comment(id: u64, author: &str, association: &str, bot: bool, body: &str) -> Comment {
    Comment {
        id,
        author: author.into(),
        author_association: association.into(),
        author_is_bot: bot,
        body: body.into(),
        created_at: chrono::Utc::now() + chrono::Duration::seconds(id as i64),
        url: format!("c{id}"),
    }
}

const PLAN_71: &str = "---\nissue: m0x6A/rubato#71\n---\n## Affected parts\n| Node | Status | What changes | Seams |\n| --- | --- | --- | --- |\n| rubato-server | affected | x | server-github |\n## O-rows\n| Seam | Breaks like | Signal | Panel | Owner |\n| --- | --- | --- | --- | --- |\n| server-github | y | z | p | rubato-server |\n## Tasks\n- [ ] T1\n";

/// One plan on `issue/71-plan`, pinned, then the comments given; one poll.
async fn issue_71_with(comments: Vec<Comment>) -> (Harness, rubato_protocol::IssueSummary) {
    let h = harness().await;
    h.github.with(|g| {
        g.branches
            .get_mut("m0x6A/rubato")
            .unwrap()
            .push(("issue/71-plan".into(), "s71".into()));
        g.files.insert(
            (
                "m0x6A/rubato".into(),
                "docs/plans/71.md".into(),
                "issue/71-plan".into(),
            ),
            PLAN_71.to_owned(),
        );
        g.comments.insert(("m0x6A/rubato".into(), 71), comments);
    });
    h.http
        .post(format!("{}{}", h.url, pin_routes::PINS))
        .json(&PinRequest {
            issue: IssueRef::new("m0x6A/rubato", 71),
            target: MapRef::node("rubato-server"),
        })
        .send()
        .await
        .unwrap();
    tasks::poll_once(&h.app).await.unwrap();
    let ov = h.overview("m0x6A").await;
    let one = ov
        .issues
        .into_iter()
        .find(|i| i.issue.number == 71)
        .expect("issue 71 in the overview");
    (h, one)
}

/// ADR 0027: `Review:` and `Approved:` count only from members. The repo is public, so a
/// stranger's comment and a Bot's must not show a badge.
#[tokio::test]
async fn reviews_and_approvals_count_only_from_members() {
    let sha = rubato_server::plans::approval_hash(PLAN_71);
    let approve = format!("Approved: plan {}", &sha[..10]);
    let (_h, one) = issue_71_with(vec![
        comment(1, "stranger", "NONE", false, "Review: full — passed"),
        comment(2, "helper[bot]", "NONE", true, &approve),
        comment(3, "drive-by", "CONTRIBUTOR", false, &approve),
        comment(4, "rubato-app[bot]", "MEMBER", true, &approve),
        comment(
            5,
            "m0x6A",
            "OWNER",
            false,
            "Decision: Keep it\n\n## Chosen\nyes",
        ),
    ])
    .await;
    assert!(one.review.is_none(), "{:?}", one.review);
    assert!(one.approval.is_none(), "{:?}", one.approval);
    assert_eq!(one.decisions.len(), 1, "Decision: parsing is unchanged");

    let (_h, one) = issue_71_with(vec![
        comment(
            1,
            "m0x6A",
            "OWNER",
            false,
            "Review: full — passed after fixes",
        ),
        comment(2, "teammate", "MEMBER", false, &approve),
    ])
    .await;
    let review = one.review.expect("a member's review");
    assert_eq!(
        (review.track.as_str(), review.outcome.as_str()),
        ("full", "passed after fixes")
    );
    let approval = one.approval.expect("a member's approval");
    assert_eq!(approval.record.author, "teammate");
    assert_eq!(approval.version, rubato_protocol::ApprovalVersion::Current);
    assert_eq!(approval.current_sha.as_deref(), Some(sha.as_str()));
}

/// Issue #164, ADR 0065: `Decision:` counts only from members, like `Review:` and `Approved:`.
/// The repo is public, so a stranger's, a contributor's and a Bot's decision must not show, and
/// a row an older server stored for an outsider's comment goes.
#[tokio::test]
async fn decisions_count_only_from_members() {
    let decision = |t: &str| format!("Decision: {t}\n\n## Chosen\nyes");
    let (_h, one) = issue_71_with(vec![
        comment(1, "stranger", "NONE", false, &decision("From a stranger")),
        comment(
            2,
            "drive-by",
            "CONTRIBUTOR",
            false,
            &decision("From a contributor"),
        ),
        comment(3, "helper[bot]", "MEMBER", true, &decision("From a Bot")),
        comment(4, "teammate", "MEMBER", false, &decision("From the team")),
    ])
    .await;
    let titles: Vec<&str> = one.decisions.iter().map(|d| d.title.as_str()).collect();
    assert_eq!(titles, ["From the team"], "{:?}", one.decisions);

    // A row an older server stored for comment 1, before the author was checked.
    let (h, _) = issue_71_with(vec![comment(
        1,
        "stranger",
        "NONE",
        false,
        &decision("From a stranger"),
    )])
    .await;
    let stored = rubato_protocol::DecisionRecord {
        issue: IssueRef::new("m0x6A/rubato", 71),
        comment_id: 1,
        author: "stranger".into(),
        title: "From a stranger".into(),
        context: None,
        options: None,
        chosen: Some("yes".into()),
        why: None,
        created_at: chrono::Utc::now(),
        url: "c1".into(),
    };
    sqlx::query(
        "INSERT OR REPLACE INTO decisions (tenant_id, repo, number, comment_id, record) VALUES ('default', ?, ?, ?, ?)",
    )
    .bind("m0x6A/rubato")
    .bind(71_i64)
    .bind(1_i64)
    .bind(serde_json::to_string(&stored).unwrap())
    .execute(&h.app.db)
    .await
    .unwrap();
    tasks::poll_once(&h.app).await.unwrap();
    let ov = h.overview("m0x6A").await;
    let one = ov.issues.iter().find(|i| i.issue.number == 71).unwrap();
    assert!(one.decisions.is_empty(), "{:?}", one.decisions);
}

/// Ticking a task keeps the approval current; editing the spec makes it stale, a finding.
#[tokio::test]
async fn editing_the_plan_makes_an_approval_stale() {
    let sha = rubato_server::plans::approval_hash(PLAN_71);
    let (h, one) = issue_71_with(vec![comment(
        1,
        "m0x6A",
        "OWNER",
        false,
        &format!("Approved: plan {sha}"),
    )])
    .await;
    assert_eq!(
        one.approval.unwrap().version,
        rubato_protocol::ApprovalVersion::Current
    );
    let file = (
        "m0x6A/rubato".to_string(),
        "docs/plans/71.md".to_string(),
        "issue/71-plan".to_string(),
    );
    // Tick the task (a new head, so the plan is read again).
    h.github.with(|g| {
        g.files
            .insert(file.clone(), PLAN_71.replace("- [ ] T1", "- [x] T1"));
        g.branches
            .get_mut("m0x6A/rubato")
            .unwrap()
            .iter_mut()
            .filter(|(n, _)| n == "issue/71-plan")
            .for_each(|b| b.1 = "s71-ticked".into());
    });
    tasks::poll_once(&h.app).await.unwrap();
    let ov = h.overview("m0x6A").await;
    let one = ov.issues.iter().find(|i| i.issue.number == 71).unwrap();
    assert_eq!(
        one.approval.as_ref().unwrap().version,
        rubato_protocol::ApprovalVersion::Current,
        "ticking a task keeps the approval current"
    );
    // Change the spec.
    h.github.with(|g| {
        g.files
            .insert(file.clone(), PLAN_71.replace("| x |", "| reworded |"));
        g.branches
            .get_mut("m0x6A/rubato")
            .unwrap()
            .iter_mut()
            .filter(|(n, _)| n == "issue/71-plan")
            .for_each(|b| b.1 = "s71-edited".into());
    });
    tasks::poll_once(&h.app).await.unwrap();
    let ov = h.overview("m0x6A").await;
    let one = ov.issues.iter().find(|i| i.issue.number == 71).unwrap();
    assert_eq!(
        one.approval.as_ref().unwrap().version,
        rubato_protocol::ApprovalVersion::Earlier
    );
    assert!(
        ov.findings.iter().any(|f| matches!(f, Finding::ApprovalStale { issue, approved_sha, .. } if issue.number == 71 && approved_sha == &sha)),
        "{:?}",
        ov.findings
    );
}

/// Two `issue/71-*` branches: the plan is read from the first one listed, the approval names
/// the other. Rubato reads the plan on the branch the approval names (one file read on the full
/// lane) and compares with that.
#[tokio::test]
async fn an_approval_on_another_branch_is_compared_with_that_branch() {
    let sha = rubato_server::plans::approval_hash(PLAN_71);
    let h = harness().await;
    h.github.with(|g| {
        let b = g.branches.get_mut("m0x6A/rubato").unwrap();
        b.push(("issue/71-create-issue".into(), "s71c".into()));
        b.push(("issue/71-plan".into(), "s71".into()));
        for (branch, text) in [
            (
                "issue/71-create-issue",
                PLAN_71.replace("| x |", "| later work |"),
            ),
            ("issue/71-plan", PLAN_71.to_owned()),
        ] {
            g.files.insert(
                (
                    "m0x6A/rubato".into(),
                    "docs/plans/71.md".into(),
                    branch.into(),
                ),
                text,
            );
        }
        g.comments.insert(
            ("m0x6A/rubato".into(), 71),
            vec![comment(
                1,
                "m0x6A",
                "OWNER",
                false,
                &format!("Approved: plan {sha} on issue/71-plan"),
            )],
        );
    });
    h.http
        .post(format!("{}{}", h.url, pin_routes::PINS))
        .json(&PinRequest {
            issue: IssueRef::new("m0x6A/rubato", 71),
            target: MapRef::node("rubato-server"),
        })
        .send()
        .await
        .unwrap();
    tasks::poll_once(&h.app).await.unwrap();
    let ov = h.overview("m0x6A").await;
    let one = ov.issues.iter().find(|i| i.issue.number == 71).unwrap();
    assert_eq!(
        one.plan.as_ref().and_then(|p| p.git_ref.as_deref()),
        Some("issue/71-create-issue"),
        "the plan is read from the first branch"
    );
    let approval = one.approval.as_ref().unwrap();
    assert_eq!(approval.version, rubato_protocol::ApprovalVersion::Current);
    assert!(
        !ov.findings
            .iter()
            .any(|f| matches!(f, Finding::ApprovalStale { .. })),
        "{:?}",
        ov.findings
    );
    let calls = h.github.calls();
    assert!(
        calls
            .iter()
            .any(|(n, a)| *n == "file" && a.contains("issue/71-plan")),
        "the named branch's plan is read: {calls:?}"
    );
}

/// Plan 122 §D6: at start the composition root fills the kernel's session cache from the stored
/// snapshots, so approval sees the owner's working session before its companion reconnects.
#[tokio::test]
async fn the_session_cache_starts_from_the_stored_snapshots() {
    let h = harness().await;
    let companion = Uuid::new_v4();
    let session = rubato_protocol::SessionState {
        session_id: Some("s1".into()),
        companion_id: companion,
        user: "m0x6A".into(),
        tmux: None,
        cwd: "/w".into(),
        worktree: None,
        branch: Some("issue/122-x".into()),
        repo: Some("m0x6A/rubato".into()),
        issue: Some(IssueRef::new("m0x6A/rubato", 122)),
        status: rubato_protocol::SessionStatus::Working,
        source: rubato_protocol::StateSource::Hook,
        last_seen: chrono::Utc::now(),
        spend_usd: None,
        branch_drift: None,
        blocked_by: None,
        launch_id: None,
        hooks_lost: false,
    };
    sqlx::query(
        "INSERT INTO session_snapshots (companion_id, sessions, updated_at) VALUES (?, ?, ?)",
    )
    .bind(companion.to_string())
    .bind(serde_json::to_string(&vec![session.clone()]).unwrap())
    .bind(chrono::Utc::now().to_rfc3339())
    .execute(&h.app.db)
    .await
    .unwrap();
    assert!(
        h.app.latest_sessions().is_empty(),
        "nothing before the start"
    );
    tasks::warm_sessions(&h.app).await.unwrap();
    assert_eq!(h.app.latest_sessions(), vec![session]);
}

#[tokio::test]
async fn derived_state_is_never_stored() {
    let h = harness().await;
    let mut cols = db::all_columns(&h.app.db).await.unwrap();
    assert!(cols.len() > 30, "schema has columns");
    // The context graph's own file is checked with the rest (ADR 0084).
    let graph = rubato_graph::Store::open("sqlite::memory:").await.unwrap();
    let graph_cols = graph.all_columns().await.unwrap();
    assert!(graph_cols.len() >= 25, "the graph file has columns");
    cols.extend(graph_cols);
    let offenders: Vec<_> = cols
        .iter()
        .filter(|(t, c)| {
            c == "progress" || c == "progress_state" || t == "progress" || t == "issue_states"
        })
        .collect();
    assert!(
        offenders.is_empty(),
        "progress must be derived, found {offenders:?}"
    );
    println!(
        "checked {} columns in {} tables",
        cols.len(),
        cols.iter()
            .map(|(t, _)| t)
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    );
}

/// #105: the web's freshness bar drains over the server's N, not a constant of its own. Fails
/// on purpose if the handler writes `Limits::default()` instead of the configured value.
/// ADR 0071, plan 226 §3: the overview carries the newest line of each live launched session,
/// with the companion it came from, and leaves out a line whose launch is no longer live. The
/// progress of the issue is the same with and without it.
#[tokio::test]
async fn the_overview_carries_live_agent_lines_and_nothing_else() {
    let h = harness().await;
    let (c, live, gone) = (Uuid::from_u128(1), Uuid::from_u128(10), Uuid::from_u128(11));
    let before = h.overview("m0x6A").await;
    let now = chrono::Utc::now();
    rubato_server::agent_reports::record(
        &h.app.db,
        &rubato_server::kernel::tenancy::TenantId::default_tenant(),
        c,
        live,
        "designing the seam",
        &["rubato-server".into()],
        now,
    )
    .await
    .unwrap();
    rubato_server::agent_reports::record(
        &h.app.db,
        &rubato_server::kernel::tenancy::TenantId::default_tenant(),
        c,
        gone,
        "ended",
        &[],
        now,
    )
    .await
    .unwrap();
    let mut s: rubato_protocol::SessionState = serde_json::from_value(serde_json::json!({
        "session_id": "s", "companion_id": c, "user": "m0x6A", "cwd": "/w",
        "status": "idle", "source": "launch", "last_seen": now,
    }))
    .unwrap();
    s.launch_id = Some(live);
    h.app.set_sessions(c, vec![s]);
    let after = h.overview("m0x6A").await;
    assert_eq!(after.agent_lines.len(), 1, "{:?}", after.agent_lines);
    let line = &after.agent_lines[0];
    assert_eq!(
        (line.companion_id, line.launch_id, line.doing.as_str()),
        (c, live, "designing the seam")
    );
    assert_eq!(line.parts, vec!["rubato-server".to_owned()]);
    let progress = |o: &rubato_protocol::Overview| {
        o.issues
            .iter()
            .map(|i| (i.issue.clone(), i.progress.state))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        progress(&before),
        progress(&after),
        "a line is never progress"
    );
    println!("checked 2 agent lines, 1 shown");
}

#[tokio::test]
async fn the_overview_carries_the_configured_companion_threshold() {
    let h = harness_with(|c| c.limits.companion_silent_secs = 300).await;
    assert_eq!(h.overview("m0x6A").await.companion_silent_secs, 300);
    let d = harness().await;
    assert_eq!(d.overview("m0x6A").await.companion_silent_secs, 600);
    println!("checked the threshold on 2 overviews");
}

#[tokio::test]
async fn bad_and_revoked_tokens_are_refused() {
    let h = harness().await;
    let req = format!(
        "ws://{}{}",
        h.url.trim_start_matches("http://"),
        pr::COMPANION_WS
    )
    .into_client_request()
    .unwrap();
    let mut bad = req.clone();
    bad.headers_mut()
        .insert("authorization", "Bearer nope".parse().unwrap());
    let err = tokio_tungstenite::connect_async(bad)
        .await
        .expect_err("refused");
    assert!(err.to_string().contains("401"), "{err}");

    let (companion_id, token) = h.pair("m0x6A").await;
    let ws = h.connect(&token).await;
    drop(ws);
    let r = h
        .http
        .delete(format!("{}{}/{}", h.url, pr::PAIRINGS, companion_id))
        .header("x-rubato-dev-user", "alice")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404, "alice cannot revoke m0x6A's companion");
    let r = h
        .http
        .delete(format!("{}{}/{}", h.url, pr::PAIRINGS, companion_id))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    let mut revoked = req;
    revoked
        .headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    assert!(tokio_tungstenite::connect_async(revoked).await.is_err());
}

impl Harness {
    async fn start_pairing(&self, hostname: &str, version: &str) -> reqwest::Response {
        self.http
            .post(format!("{}{}", self.url, pr::PAIR_START))
            .json(&PairStartRequest {
                companion_id: Uuid::new_v4(),
                hostname: hostname.into(),
                companion_version: version.into(),
            })
            .send()
            .await
            .unwrap()
    }

    async fn code_rows(&self) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM pairing_codes")
            .fetch_one(&self.app.db)
            .await
            .unwrap()
    }
}

/// #168: the anonymous start refuses strings longer than the protocol allows, storing nothing.
#[tokio::test]
async fn pair_start_refuses_long_fields() {
    use rubato_protocol::pairing::PAIR_FIELD_MAX_CHARS;
    let h = harness().await;
    let long = "é".repeat(PAIR_FIELD_MAX_CHARS + 1);
    let fits = "é".repeat(PAIR_FIELD_MAX_CHARS);
    let r = h.start_pairing(&long, "t").await;
    assert_eq!(r.status(), 422, "hostname too long");
    assert!(r.text().await.unwrap().contains("hostname"));
    let r = h.start_pairing("h", &long).await;
    assert_eq!(r.status(), 422, "companion_version too long");
    assert!(r.text().await.unwrap().contains("companion_version"));
    assert_eq!(h.code_rows().await, 0, "nothing stored for a refused start");
    assert_eq!(h.start_pairing(&fits, &fits).await.status(), 200);
    assert_eq!(h.code_rows().await, 1);
    println!("checked 3 starts: 2 too long refused, 1 at the limit stored");
}

/// #168: at most `pairing_max_pending` codes wait at once; approving one frees a place.
#[tokio::test]
async fn pair_start_caps_pending_codes() {
    let h = harness_with(|c| c.pairing_max_pending = 3).await;
    let mut codes = Vec::new();
    for _ in 0..3 {
        let r = h.start_pairing("h", "t").await;
        assert_eq!(r.status(), 200);
        codes.push(r.json::<PairStartResponse>().await.unwrap());
    }
    let r = h.start_pairing("h", "t").await;
    assert_eq!(r.status(), 429, "the fourth pending code is refused");
    assert!(r.text().await.unwrap().contains("try again"));
    assert_eq!(h.code_rows().await, 3);
    let approve = h
        .http
        .post(format!("{}{}", h.url, pr::PAIR_APPROVE))
        .header("x-rubato-dev-user", "bob")
        .json(&PairApproveRequest {
            user_code: codes[0].user_code.clone(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(approve.status(), 200);
    assert_eq!(
        h.start_pairing("h", "t").await.status(),
        200,
        "a place freed"
    );
    println!("checked 5 starts against a cap of 3: 4 stored, 1 refused");
}

/// #168: ten people approving one code at once pair it once. A race test can pass by luck;
/// `claim_refuses_a_code_already_claimed` in the store is the one that fails on purpose.
#[tokio::test]
async fn concurrent_approvals_of_one_code_pair_once() {
    let h = harness().await;
    let start: PairStartResponse = h.start_pairing("h", "t").await.json().await.unwrap();
    let approvals = (0..10).map(|i| {
        h.http
            .post(format!("{}{}", h.url, pr::PAIR_APPROVE))
            .header("x-rubato-dev-user", format!("user{i}"))
            .json(&PairApproveRequest {
                user_code: start.user_code.clone(),
            })
            .send()
    });
    let statuses: Vec<u16> = futures_util::future::join_all(approvals)
        .await
        .into_iter()
        .map(|r| r.unwrap().status().as_u16())
        .collect();
    assert_eq!(
        statuses.iter().filter(|s| **s == 200).count(),
        1,
        "{statuses:?}"
    );
    assert_eq!(
        statuses.iter().filter(|s| **s == 404).count(),
        9,
        "{statuses:?}"
    );
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pairings")
        .fetch_one(&h.app.db)
        .await
        .unwrap();
    assert_eq!(rows, 1);
    println!("checked 10 concurrent approvals of one code: 1 paired, 9 refused");
}

impl Harness {
    /// Starts a pairing for `companion_id` and approves it as `as_user`, without asserting the
    /// outcome. Returns the approve response and the device code.
    async fn start_and_approve(
        &self,
        as_user: &str,
        companion_id: Uuid,
    ) -> (reqwest::Response, String) {
        let start: PairStartResponse = self
            .http
            .post(format!("{}{}", self.url, pr::PAIR_START))
            .json(&PairStartRequest {
                companion_id,
                hostname: format!("{as_user}-host"),
                companion_version: "t".into(),
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let approve = self
            .http
            .post(format!("{}{}", self.url, pr::PAIR_APPROVE))
            .header("x-rubato-dev-user", as_user)
            .json(&PairApproveRequest {
                user_code: start.user_code,
            })
            .send()
            .await
            .unwrap();
        (approve, start.device_code)
    }

    async fn poll_code(&self, device_code: &str) -> PairPollResponse {
        self.http
            .post(format!("{}{}", self.url, pr::PAIR_POLL))
            .json(&PairPollRequest {
                device_code: device_code.to_owned(),
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn pairings_of(&self, as_user: &str) -> Vec<PairingInfo> {
        self.http
            .get(format!("{}{}", self.url, pr::PAIRINGS))
            .header("x-rubato-dev-user", as_user)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn ws_status(&self, token: &str) -> Result<(), String> {
        let mut req = format!(
            "ws://{}{}",
            self.url.trim_start_matches("http://"),
            pr::COMPANION_WS
        )
        .into_client_request()
        .unwrap();
        req.headers_mut()
            .insert("authorization", format!("Bearer {token}").parse().unwrap());
        tokio_tungstenite::connect_async(req)
            .await
            .map(drop)
            .map_err(|e| e.to_string())
    }
}

/// Issue #160: a teammate who knows another person's companion id (the overview lists it) must
/// not take that pairing over by approving a code they started with that id.
#[tokio::test]
async fn a_teammate_cannot_take_over_another_persons_companion() {
    let h = harness().await;
    let (x, bob_token) = h.pair_as("bob", Uuid::new_v4()).await;
    let before = h.pairings_of("bob").await;

    let (approve, device_code) = h.start_and_approve("alice", x).await;
    assert_eq!(approve.status(), 409, "alice cannot take bob's companion");
    let text = approve.text().await.unwrap();
    assert!(text.contains("another person"), "{text}");
    assert_eq!(
        h.poll_code(&device_code).await,
        PairPollResponse::Denied,
        "the refused code is denied, so its companion stops polling"
    );

    assert_eq!(
        h.pairings_of("bob").await,
        before,
        "bob's pairing unchanged"
    );
    assert!(h.pairings_of("alice").await.is_empty(), "alice got nothing");
    h.ws_status(&bob_token)
        .await
        .expect("bob's companion still connects");
    println!("checked 1 takeover: 409, denied, owner unchanged, owner still connects");
}

/// Issue #160: a revoked pairing still carries its owner's identity and history; only the owner
/// may pair that companion id again.
#[tokio::test]
async fn a_revoked_companion_stays_with_its_owner() {
    let h = harness().await;
    let (x, _) = h.pair_as("bob", Uuid::new_v4()).await;
    let r = h
        .http
        .delete(format!("{}{}/{}", h.url, pr::PAIRINGS, x))
        .header("x-rubato-dev-user", "bob")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);

    let (approve, device_code) = h.start_and_approve("alice", x).await;
    assert_eq!(
        approve.status(),
        409,
        "alice cannot take bob's revoked companion"
    );
    assert_eq!(h.poll_code(&device_code).await, PairPollResponse::Denied);
    let bobs = h.pairings_of("bob").await;
    assert_eq!(bobs.len(), 1);
    assert!(bobs[0].revoked_at.is_some(), "still bob's, still revoked");

    let (again, _) = h.pair_as("bob", x).await;
    assert_eq!(again, x);
    let bobs = h.pairings_of("bob").await;
    assert_eq!(bobs[0].revoked_at, None, "bob paired it again");
    println!("checked 2 approvals of a revoked companion: other person 409, owner 200");
}

/// The path #160 must keep: pairing your own companion again replaces its token.
#[tokio::test]
async fn pairing_your_own_companion_again_replaces_the_token() {
    let h = harness().await;
    let (x, first) = h.pair_as("bob", Uuid::new_v4()).await;
    let (_, second) = h.pair_as("bob", x).await;
    let refused = h
        .ws_status(&first)
        .await
        .expect_err("the old token is gone");
    assert!(refused.contains("401"), "{refused}");
    h.ws_status(&second).await.expect("the new token connects");
    assert_eq!(h.pairings_of("bob").await.len(), 1);
    println!("checked 2 tokens for one companion: old 401, new connects");
}

type CompanionWs =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// The next server message, or `None` once the socket has closed. Panics if the socket stays
/// open and silent: that is the bug in #161.
async fn next_or_closed(ws: &mut CompanionWs) -> Option<ServerMessage> {
    let next = tokio::time::timeout(std::time::Duration::from_secs(5), ws.next())
        .await
        .expect("the socket stayed open");
    match next {
        Some(Ok(Message::Text(t))) => {
            Some(serde_json::from_str::<ServerEnvelope>(&t).unwrap().message)
        }
        _ => None,
    }
}

async fn snapshots_of(h: &Harness, companion_id: Uuid) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM session_snapshots WHERE companion_id = ?")
        .bind(companion_id.to_string())
        .fetch_one(&h.app.db)
        .await
        .unwrap()
}

/// #161: revoking a connected companion ends its socket, and what it sends after is not stored.
#[tokio::test]
async fn a_revoked_companion_is_disconnected_and_stores_nothing() {
    let h = harness().await;
    let (companion_id, token) = h.pair("m0x6A").await;
    let mut ws = h.connect(&token).await;
    let hello = with_companion(Harness::fixture("companion_hello.json"), companion_id);
    assert!(matches!(
        send(&mut ws, &hello).await,
        ServerMessage::Welcome { .. }
    ));
    let r = h
        .http
        .delete(format!("{}{}/{}", h.url, pr::PAIRINGS, companion_id))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);

    let Some(ServerMessage::Error { code, .. }) = next_or_closed(&mut ws).await else {
        panic!("no auth error after revoke")
    };
    assert_eq!(code, "auth");
    assert!(
        next_or_closed(&mut ws).await.is_none(),
        "the socket closes after the error"
    );
    let sessions = with_companion(Harness::fixture("companion_sessions.json"), companion_id);
    let _ = ws
        .send(Message::Text(
            serde_json::to_string(&sessions).unwrap().into(),
        ))
        .await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(snapshots_of(&h, companion_id).await, 0, "nothing stored");
    println!("checked 1 revoked socket: error, close, 0 snapshots");
}

/// #161: an envelope on a socket whose pairing was revoked behind its back is refused before
/// anything is recorded, whatever the in-memory table says.
#[tokio::test]
async fn an_envelope_after_revocation_is_dropped() {
    let h = harness().await;
    let (companion_id, token) = h.pair("m0x6A").await;
    let mut ws = h.connect(&token).await;
    let hello = with_companion(Harness::fixture("companion_hello.json"), companion_id);
    assert!(matches!(
        send(&mut ws, &hello).await,
        ServerMessage::Welcome { .. }
    ));
    sqlx::query("UPDATE pairings SET revoked_at = '2026-11-15T00:00:00Z' WHERE companion_id = ?")
        .bind(companion_id.to_string())
        .execute(&h.app.db)
        .await
        .unwrap();
    let sessions = with_companion(Harness::fixture("companion_sessions.json"), companion_id);
    ws.send(Message::Text(
        serde_json::to_string(&sessions).unwrap().into(),
    ))
    .await
    .unwrap();
    let reply = next_or_closed(&mut ws).await;
    assert!(
        matches!(&reply, Some(ServerMessage::Error { code, .. }) if code == "auth"),
        "{reply:?}"
    );
    assert!(
        next_or_closed(&mut ws).await.is_none(),
        "then the socket closes"
    );
    assert_eq!(snapshots_of(&h, companion_id).await, 0, "nothing stored");
    let events: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM companion_events WHERE companion_id = ?")
            .bind(companion_id.to_string())
            .fetch_one(&h.app.db)
            .await
            .unwrap();
    assert_eq!(events, 1, "only the hello was recorded");
    println!("checked 1 envelope after revocation: refused, 0 snapshots, 1 event");
}

/// #161: a second connection for one companion closes the first, and the first's exit does not
/// take the second out of the table.
#[tokio::test]
async fn a_second_connection_replaces_the_first() {
    let h = harness().await;
    let issue = IssueRef::new("m0x6A/rubato", 3);
    let r = h
        .http
        .post(format!("{}{}", h.url, pin_routes::PINS))
        .json(&PinRequest {
            issue: issue.clone(),
            target: MapRef::node("skill-rubato"),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    let (companion_id, token) = h.pair("m0x6A").await;
    let mut first = h.connect(&token).await;
    let hello = with_companion(Harness::fixture("companion_hello.json"), companion_id);
    assert!(matches!(
        send(&mut first, &hello).await,
        ServerMessage::Welcome { .. }
    ));
    let mut second = h.connect(&token).await;
    let mut hello2 = hello;
    hello2.seq = 2;
    assert!(matches!(
        send(&mut second, &hello2).await,
        ServerMessage::Welcome { .. }
    ));
    assert!(
        next_or_closed(&mut first).await.is_none(),
        "the older socket is closed"
    );
    // Let the older socket's handler finish its exit before launching.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let r = h
        .http
        .post(format!("{}{}", h.url, launch_routes::LAUNCH))
        .json(&serde_json::json!({ "issue": issue, "slug": "skill", "companion_id": companion_id }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    let Some(ServerMessage::Launch(_)) = next_or_closed(&mut second).await else {
        panic!("the launch reaches the newer socket")
    };
    println!("checked 2 connections for 1 companion: older closed, newer launched");
}

/// ADR 0062: a headless companion says so in its Hello; its lane keeps the badge offline, and an
/// older Hello without `client` reads as interactive.
#[tokio::test]
async fn the_pairing_shows_a_headless_companion_even_offline() {
    let h = harness().await;
    let (companion_id, token) = h.pair("m0x6A").await;
    let list = || async {
        h.http
            .get(format!("{}{}", h.url, pr::PAIRINGS))
            .send()
            .await
            .unwrap()
            .json::<Vec<rubato_protocol::PairingInfo>>()
            .await
            .unwrap()
    };
    assert_eq!(
        list().await[0].client,
        rubato_protocol::ClientKind::Interactive
    );
    let mut ws = h.connect(&token).await;
    let mut hello = with_companion(Harness::fixture("companion_hello.json"), companion_id);
    if let CompanionMessage::Hello { client, .. } = &mut hello.message {
        assert_eq!(
            *client,
            rubato_protocol::ClientKind::Interactive,
            "the old fixture"
        );
        *client = rubato_protocol::ClientKind::Headless;
    }
    let _ = send(&mut ws, &hello).await;
    drop(ws);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let got = list().await;
    assert_eq!(got[0].client, rubato_protocol::ClientKind::Headless);
    assert!(!got[0].connected, "offline, still headless");
}

/// ADR 0062: revoking a connected companion sends `Error { auth }` and closes its socket, so no
/// envelope it sends afterwards is applied. Before, the socket stayed open (`ws.rs` only stopped
/// sending), and this fails there.
#[tokio::test]
async fn a_revoked_companions_open_socket_is_closed() {
    let h = harness().await;
    let (companion_id, token) = h.pair("m0x6A").await;
    let mut ws = h.connect(&token).await;
    let hello = with_companion(Harness::fixture("companion_hello.json"), companion_id);
    let _ = send(&mut ws, &hello).await;
    let r = h
        .http
        .delete(format!("{}{}/{}", h.url, pr::PAIRINGS, companion_id))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    let mut saw_error = false;
    let closed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            match ws.next().await {
                Some(Ok(Message::Text(t))) => {
                    let env: ServerEnvelope = serde_json::from_str(&t).unwrap();
                    if matches!(env.message, ServerMessage::Error { ref code, .. } if code == "auth") {
                        saw_error = true;
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                Some(Ok(_)) => {}
            }
        }
    })
    .await;
    assert!(saw_error, "the companion is told why");
    assert!(closed.is_ok(), "the socket stays open after the revoke");
    let before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM companion_events")
        .fetch_one(&h.app.db)
        .await
        .unwrap();
    let heartbeat = with_companion(Harness::fixture("companion_heartbeat.json"), companion_id);
    let _ = ws
        .send(Message::Text(
            serde_json::to_string(&heartbeat).unwrap().into(),
        ))
        .await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM companion_events")
        .fetch_one(&h.app.db)
        .await
        .unwrap();
    assert_eq!(after, before, "an envelope after the revoke is not applied");
}

/// ADR 0053, plan 122 §D7: a session plans in Rubato only after the cutover and through a
/// companion that announced every part of it; otherwise it plans in Git, and the command says so.
#[tokio::test]
async fn a_launch_plans_in_rubato_only_after_the_cutover_with_a_capable_companion() {
    async fn planning_of(cutover: bool, caps: &[&str]) -> rubato_protocol::PlanningMode {
        let h = harness_with(|c| {
            if cutover {
                c.comment_approvals_until = Some(chrono::Utc::now());
            }
        })
        .await;
        let (companion_id, token) = h.pair("m0x6A").await;
        let mut ws = h.connect(&token).await;
        let mut hello = with_companion(Harness::fixture("companion_hello.json"), companion_id);
        if let CompanionMessage::Hello { capabilities, .. } = &mut hello.message {
            *capabilities = caps.iter().map(|c| (*c).to_owned()).collect();
        }
        let _ = send(&mut ws, &hello).await;
        let issue = IssueRef::new("m0x6A/rubato", 3);
        h.http
            .post(format!("{}{}", h.url, pin_routes::PINS))
            .json(&PinRequest {
                issue: issue.clone(),
                target: MapRef::node("skill-rubato"),
            })
            .send()
            .await
            .unwrap();
        let r = h
            .http
            .post(format!("{}{}", h.url, launch_routes::LAUNCH))
            .json(&serde_json::json!({ "issue": issue, "slug": "skill" }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
        let launched: rubato_protocol::LaunchResponse = r.json().await.unwrap();
        // The prompt matches the mode: a Rubato session is told to draft, not to commit.
        assert_eq!(
            launched
                .command
                .prompt
                .contains("This session plans in Rubato"),
            launched.command.planning == rubato_protocol::PlanningMode::Rubato,
            "{}",
            launched.command.prompt
        );
        launched.command.planning
    }
    use rubato_protocol::PlanningMode::{Git, Rubato};
    let all = [
        "session_input",
        "draft_mirror",
        "plan_handoff",
        "skill:0.2.0",
    ];
    assert_eq!(planning_of(true, &all).await, Rubato);
    assert_eq!(planning_of(false, &all).await, Git, "before the cutover");
    assert_eq!(
        planning_of(
            true,
            &[
                "session_input",
                "draft_mirror",
                "plan_handoff",
                "skill:0.1.0"
            ]
        )
        .await,
        Git,
        "a skill without plan.ts handoff"
    );
    assert_eq!(planning_of(true, &[]).await, Git, "an older companion");
}

#[tokio::test]
async fn launch_goes_only_to_the_callers_own_connected_companion() {
    let h = harness().await;
    let (companion_id, token) = h.pair("m0x6A").await;
    let mut ws = h.connect(&token).await;
    let _ = send(
        &mut ws,
        &with_companion(Harness::fixture("companion_hello.json"), companion_id),
    )
    .await;
    let issue = IssueRef::new("m0x6A/rubato", 3);
    h.http
        .post(format!("{}{}", h.url, pin_routes::PINS))
        .json(&PinRequest {
            issue: issue.clone(),
            target: MapRef::node("skill-rubato"),
        })
        .send()
        .await
        .unwrap();
    let body = serde_json::json!({ "issue": issue, "slug": "skill" });

    // Alice has no companion: nothing to launch into.
    let r = h
        .http
        .post(format!("{}{}", h.url, launch_routes::LAUNCH))
        .header("x-rubato-dev-user", "alice")
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 409, "{}", r.text().await.unwrap());
    // Alice naming m0x6A's companion is forbidden.
    let r = h
        .http
        .post(format!("{}{}", h.url, launch_routes::LAUNCH))
        .header("x-rubato-dev-user", "alice")
        .json(&serde_json::json!({ "issue": issue, "companion_id": companion_id }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    // The owner launches; the command arrives on the websocket with the right branch and attributes.
    let r = h
        .http
        .post(format!("{}{}", h.url, launch_routes::LAUNCH))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    let Some(Ok(Message::Text(t))) = ws.next().await else {
        panic!("no launch on the socket")
    };
    let env: ServerEnvelope = serde_json::from_str(&t).unwrap();
    let ServerMessage::Launch(cmd) = env.message else {
        panic!("{:?}", env.message)
    };
    assert_eq!(cmd.user, "m0x6A");
    assert_eq!(cmd.branch, "issue/3-skill");
    assert_eq!(cmd.node_ids, vec!["skill-rubato".to_string()]);
    assert_eq!(
        cmd.otel_resource.get("rubato.issue").map(String::as_str),
        Some("m0x6A/rubato#3")
    );
    assert_eq!(cmd.attempt, 1);
    assert!(cmd.prompt.contains("docs/plans/3.md"), "{}", cmd.prompt);
    // Progress: launched, no session yet → Started.
    let ov = h.overview("m0x6A").await;
    // The launch result has not arrived, so it does not count as started yet; the pin alone is Planned.
    assert_eq!(
        ov.issues
            .iter()
            .find(|i| i.issue == issue)
            .unwrap()
            .progress
            .state,
        ProgressState::Planned
    );
}

#[tokio::test]
async fn unauthenticated_requests_without_dev_user_are_401() {
    let tmp = tempfile::tempdir().unwrap();
    let db_url = format!("sqlite://{}/t.db?mode=rwc", tmp.path().display());
    let pool = db::connect(&db_url).await.unwrap();
    let mut cfg = Config::for_tests(db_url, "x");
    cfg.dev_user = None;
    let app = AppState::new(pool, cfg, Arc::new(FakeGitHub::new()) as Arc<dyn GitHubApi>);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app::router_before_tenants(app))
            .await
            .unwrap()
    });
    let r = reqwest::get(format!("http://{addr}{}", overview_routes::OVERVIEW))
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    // A room is read and posted in only by someone who may log in (ADR 0057).
    let r = reqwest::get(format!(
        "http://{addr}{}?repo=m0x6A%2Frubato&number=1&branch=issue%2F1-x",
        rubato_protocol::room::routes::ROOM
    ))
    .await
    .unwrap();
    assert_eq!(r.status(), 401);
    let r = reqwest::Client::new()
        .post(format!(
            "http://{addr}{}",
            rubato_protocol::room::routes::ROOM_MESSAGES
        ))
        .json(&rubato_protocol::RoomPostRequest {
            repo: "m0x6A/rubato".into(),
            number: 1,
            branch: "issue/1-x".into(),
            text: "hi".into(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    let r = reqwest::get(format!("http://{addr}/api/health"))
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
}

// ----- guards for the vertical-slice move (issue #20) ----------------------------------------

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

impl Harness {
    async fn web_ws(&self) -> Ws {
        let req = format!(
            "ws://{}{}?t=default",
            self.url.trim_start_matches("http://"),
            web_routes::WEB_WS
        )
        .into_client_request()
        .unwrap();
        tokio_tungstenite::connect_async(req)
            .await
            .expect("web websocket")
            .0
    }
}

/// Wait for the next `WebEvent::Changed` with this reason; other reasons are skipped.
async fn await_reason(web: &mut Ws, reason: &str) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let next = tokio::time::timeout_at(deadline, web.next())
            .await
            .unwrap_or_else(|_| panic!("no web event {reason:?} within 5 s"));
        let Some(Ok(Message::Text(t))) = next else {
            panic!("web socket closed waiting for {reason:?}")
        };
        let ev: rubato_protocol::WebEvent = serde_json::from_str(&t).unwrap();
        if let rubato_protocol::WebEvent::Changed { reason: got, .. } = ev
            && got == reason
        {
            return;
        }
    }
}

#[tokio::test]
async fn web_events_follow_every_action() {
    let h = harness().await;
    let mut web = h.web_ws().await;
    let mut checked = 0;

    // pairing approve (pairing.rs)
    let (companion_id, token) = h.pair("m0x6A").await;
    await_reason(&mut web, "pairing").await;
    checked += 1;
    // companion connected (ws_companion.rs)
    let mut ws = h.connect(&token).await;
    await_reason(&mut web, "companion connected").await;
    checked += 1;
    let _ = send(
        &mut ws,
        &with_companion(Harness::fixture("companion_hello.json"), companion_id),
    )
    .await;
    // sessions
    let _ = send(
        &mut ws,
        &with_companion(Harness::fixture("companion_sessions.json"), companion_id),
    )
    .await;
    await_reason(&mut web, "sessions").await;
    checked += 1;
    // pin (api.rs add_pin)
    let issue = IssueRef::new("m0x6A/rubato", 3);
    let pin = PinRequest {
        issue: issue.clone(),
        target: MapRef::node("skill-rubato"),
    };
    let r = h
        .http
        .post(format!("{}{}", h.url, pin_routes::PINS))
        .json(&pin)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    await_reason(&mut web, "pin").await;
    checked += 1;
    // launch from the handler (api.rs launch)
    let r = h
        .http
        .post(format!("{}{}", h.url, launch_routes::LAUNCH))
        .json(&serde_json::json!({ "issue": issue, "slug": "skill" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    await_reason(&mut web, "launch").await;
    checked += 1;
    let Some(Ok(Message::Text(t))) = ws.next().await else {
        panic!("no launch command")
    };
    let ServerMessage::Launch(cmd) = serde_json::from_str::<ServerEnvelope>(&t).unwrap().message
    else {
        panic!("expected a launch command")
    };
    // launch result from the companion (ws_companion.rs)
    let started = CompanionEnvelope {
        seq: 20,
        sent_at: chrono::Utc::now(),
        traceparent: None,
        message: CompanionMessage::Launch(rubato_protocol::LaunchResult::Started {
            command_id: cmd.id,
            session_id: cmd.session_id,
            worktree: "/w".into(),
            tmux_session: "t".into(),
            at: chrono::Utc::now(),
            draft_restored: false,
            restore_skipped: None,
        }),
    };
    let _ = send(&mut ws, &started).await;
    await_reason(&mut web, "launch").await;
    checked += 1;
    // cap hit from the handler: a launch past the attempt limit (launch/handler.rs)
    let r = h
        .http
        .post(format!("{}{}", h.url, launch_routes::LAUNCH))
        .json(&serde_json::json!({ "issue": issue, "slug": "skill", "attempt_limit": 1 }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 409, "{}", r.text().await.unwrap());
    await_reason(&mut web, "cap hit").await;
    checked += 1;
    // cap hit from the companion
    let mut cap = Harness::fixture("companion_cap_hit.json");
    cap.seq = 21;
    let _ = send(&mut ws, &cap).await;
    await_reason(&mut web, "cap hit").await;
    checked += 1;
    // stale
    let stale = CompanionEnvelope {
        seq: 22,
        sent_at: chrono::Utc::now(),
        traceparent: None,
        message: CompanionMessage::Stale(rubato_protocol::StaleSession {
            companion_id,
            session_id: Some("s".into()),
            issue: None,
            last_seen: chrono::Utc::now(),
            silent_for_secs: 900,
            at: chrono::Utc::now(),
        }),
    };
    let _ = send(&mut ws, &stale).await;
    await_reason(&mut web, "stale").await;
    checked += 1;
    // map reload (api.rs map_reload)
    let r = h
        .http
        .post(format!("{}{}", h.url, map_routes::MAP_RELOAD))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    await_reason(&mut web, "map").await;
    checked += 1;
    // unpin (api.rs remove_pin)
    let r = h
        .http
        .delete(format!("{}{}", h.url, pin_routes::PINS))
        .json(&pin)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    await_reason(&mut web, "pin").await;
    checked += 1;
    // poll (tasks.rs)
    tasks::poll_once(&h.app).await.unwrap();
    await_reason(&mut web, "poll").await;
    checked += 1;
    // companion disconnected
    ws.close(None).await.unwrap();
    await_reason(&mut web, "companion disconnected").await;
    checked += 1;
    // pairing revoke (pairing.rs)
    let r = h
        .http
        .delete(format!("{}{}/{}", h.url, pr::PAIRINGS, companion_id))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    await_reason(&mut web, "pairing").await;
    checked += 1;

    assert_eq!(checked, 14);
    println!("checked {checked} notify sites");
}

/// A paired, connected companion and an issue pinned to the map: what a launch needs.
async fn ready_to_launch(h: &Harness, issue: &IssueRef) -> (Uuid, Ws) {
    let (companion_id, token) = h.pair("m0x6A").await;
    let mut ws = h.connect(&token).await;
    let _ = send(
        &mut ws,
        &with_companion(Harness::fixture("companion_hello.json"), companion_id),
    )
    .await;
    let r = h
        .http
        .post(format!("{}{}", h.url, pin_routes::PINS))
        .json(&PinRequest {
            issue: issue.clone(),
            target: MapRef::node("skill-rubato"),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    (companion_id, ws)
}

async fn start(h: &Harness, issue: &IssueRef, attempt_limit: u32) -> reqwest::Response {
    h.http
        .post(format!("{}{}", h.url, launch_routes::LAUNCH))
        .json(
            &serde_json::json!({ "issue": issue, "slug": "skill", "attempt_limit": attempt_limit }),
        )
        .send()
        .await
        .unwrap()
}

async fn progress_of(h: &Harness, issue: &IssueRef) -> rubato_protocol::Progress {
    let ov = h.overview("m0x6A").await;
    ov.issues
        .into_iter()
        .find(|i| &i.issue == issue)
        .expect("the issue is in the overview")
        .progress
}

#[tokio::test]
async fn attempt_limit_blocks_the_issue_and_is_an_event() {
    let h = harness().await;
    let mut web = h.web_ws().await;
    let issue = IssueRef::new("m0x6A/rubato", 3);
    let (_companion_id, _ws) = ready_to_launch(&h, &issue).await;

    // The one attempt the limit allows.
    let r = start(&h, &issue, 1).await;
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    await_reason(&mut web, "launch").await;
    assert_eq!(progress_of(&h, &issue).await.state, ProgressState::Planned);

    // Past the limit: still a 409 with its message, and now an event.
    let r = start(&h, &issue, 1).await;
    assert_eq!(r.status(), 409);
    assert_eq!(
        r.text().await.unwrap(),
        "attempt limit 1 reached for m0x6A/rubato#3"
    );
    await_reason(&mut web, "cap hit").await;
    let p = progress_of(&h, &issue).await;
    assert_eq!(p.state, ProgressState::Blocked);
    assert_eq!(p.reason.as_deref(), Some("cap hit"));

    // A higher limit lets the next launch through, and the older cap hit no longer blocks.
    let r = start(&h, &issue, 5).await;
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    await_reason(&mut web, "launch").await;
    assert_eq!(progress_of(&h, &issue).await.state, ProgressState::Planned);
}

#[tokio::test]
async fn attempt_limit_does_not_block_a_running_issue() {
    let h = harness().await;
    let mut web = h.web_ws().await;
    let issue = IssueRef::new("m0x6A/rubato", 3);
    let (companion_id, mut ws) = ready_to_launch(&h, &issue).await;

    let r = start(&h, &issue, 1).await;
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    // The companion reports a working session for the issue.
    let sessions = CompanionEnvelope {
        seq: 2,
        sent_at: chrono::Utc::now(),
        traceparent: None,
        message: CompanionMessage::Sessions {
            sessions: vec![rubato_protocol::SessionState {
                session_id: Some("s-3".into()),
                companion_id,
                user: "m0x6A".into(),
                tmux: None,
                cwd: "/w".into(),
                worktree: Some("/w".into()),
                branch: Some("issue/3-skill".into()),
                repo: Some(issue.repo.clone()),
                issue: Some(issue.clone()),
                status: rubato_protocol::SessionStatus::Working,
                source: rubato_protocol::StateSource::Hook,
                last_seen: chrono::Utc::now(),
                spend_usd: None,
                branch_drift: None,
                blocked_by: None,
                launch_id: None,
                hooks_lost: false,
            }],
        },
    };
    let _ = send(&mut ws, &sessions).await;
    await_reason(&mut web, "sessions").await;
    assert_eq!(
        progress_of(&h, &issue).await.state,
        ProgressState::Designing
    );

    // Someone presses Start again during the run: refused, an event, and not Blocked.
    let r = start(&h, &issue, 1).await;
    assert_eq!(r.status(), 409, "{}", r.text().await.unwrap());
    await_reason(&mut web, "cap hit").await;
    assert_eq!(
        progress_of(&h, &issue).await.state,
        ProgressState::Designing
    );
}

/// A spend cap hit from the companion: kind `spend`, the given session and companion time.
fn spend_hit(
    issue: &IssueRef,
    seq: u64,
    session_id: &str,
    at: chrono::DateTime<chrono::Utc>,
) -> CompanionEnvelope {
    let mut cap = Harness::fixture("companion_cap_hit.json");
    if let CompanionMessage::CapHit(c) = &mut cap.message {
        c.issue = issue.clone();
        c.session_id = Some(session_id.into());
        c.at = at;
    }
    cap.seq = seq;
    cap
}

/// The companion's `Launch` result for a launch it started.
fn started(seq: u64, launched: &rubato_protocol::LaunchResponse) -> CompanionEnvelope {
    CompanionEnvelope {
        seq,
        sent_at: chrono::Utc::now(),
        traceparent: None,
        message: CompanionMessage::Launch(rubato_protocol::LaunchResult::Started {
            command_id: launched.command.id,
            session_id: launched.command.session_id,
            worktree: "/w".into(),
            tmux_session: "t".into(),
            at: chrono::Utc::now(),
            draft_restored: false,
            restore_skipped: None,
        }),
    }
}

#[tokio::test]
async fn a_spend_hit_blocks_whatever_the_companion_clock_says() {
    let h = harness().await;
    let mut web = h.web_ws().await;
    let issue = IssueRef::new("m0x6A/rubato", 3);
    let (_companion_id, mut ws) = ready_to_launch(&h, &issue).await;

    // Two runs, one after the other, each started by the companion.
    let mut runs = Vec::new();
    for seq in [2, 3] {
        let launched: rubato_protocol::LaunchResponse =
            start(&h, &issue, 3).await.json().await.unwrap();
        await_reason(&mut web, "launch").await;
        let _ = send(&mut ws, &started(seq, &launched)).await;
        await_reason(&mut web, "launch").await;
        runs.push(launched.command.session_id.to_string());
    }

    // A hit from the first run, stamped now: the second run superseded it, so it does not block.
    let _ = send(&mut ws, &spend_hit(&issue, 4, &runs[0], chrono::Utc::now())).await;
    await_reason(&mut web, "cap hit").await;
    assert_ne!(progress_of(&h, &issue).await.state, ProgressState::Blocked);

    // The second run's hit, from a companion whose clock is an hour behind: it blocks.
    let behind = chrono::Utc::now() - chrono::Duration::hours(1);
    let _ = send(&mut ws, &spend_hit(&issue, 5, &runs[1], behind)).await;
    await_reason(&mut web, "cap hit").await;
    let p = progress_of(&h, &issue).await;
    assert_eq!(p.state, ProgressState::Blocked);
    assert_eq!(p.reason.as_deref(), Some("cap hit"));
}

#[tokio::test]
async fn a_spend_hit_blocks_after_a_second_start_was_refused_as_already_running() {
    let h = harness().await;
    let mut web = h.web_ws().await;
    let issue = IssueRef::new("m0x6A/rubato", 3);
    let (_companion_id, mut ws) = ready_to_launch(&h, &issue).await;
    let result = |seq: u64, result: rubato_protocol::LaunchResult| CompanionEnvelope {
        seq,
        sent_at: chrono::Utc::now(),
        traceparent: None,
        message: CompanionMessage::Launch(result),
    };

    let first: rubato_protocol::LaunchResponse = start(&h, &issue, 3).await.json().await.unwrap();
    await_reason(&mut web, "launch").await;
    let _ = send(&mut ws, &started(2, &first)).await;
    await_reason(&mut web, "launch").await;

    // Someone presses Start again during the run; the companion refuses it.
    let second: rubato_protocol::LaunchResponse = start(&h, &issue, 3).await.json().await.unwrap();
    await_reason(&mut web, "launch").await;
    let _ = send(
        &mut ws,
        &result(
            3,
            rubato_protocol::LaunchResult::Refused {
                command_id: second.command.id,
                reason: rubato_protocol::RefusalReason::AlreadyRunning,
                detail: "running".into(),
                at: chrono::Utc::now(),
            },
        ),
    )
    .await;
    await_reason(&mut web, "launch").await;

    // The first run passes its spend cap: the issue is Blocked.
    let session = first.command.session_id.to_string();
    let _ = send(&mut ws, &spend_hit(&issue, 4, &session, chrono::Utc::now())).await;
    await_reason(&mut web, "cap hit").await;
    assert_eq!(progress_of(&h, &issue).await.state, ProgressState::Blocked);
}

#[tokio::test]
async fn a_companion_attempts_hit_blocks_whatever_the_companion_clock_says() {
    let h = harness().await;
    let mut web = h.web_ws().await;
    let issue = IssueRef::new("m0x6A/rubato", 3);
    let (_companion_id, mut ws) = ready_to_launch(&h, &issue).await;

    let r = start(&h, &issue, 3).await;
    assert_eq!(r.status(), 200);
    await_reason(&mut web, "launch").await;

    // The companion refuses the launch at its own limit check, with a clock an hour behind.
    let mut cap = spend_hit(
        &issue,
        2,
        "",
        chrono::Utc::now() - chrono::Duration::hours(1),
    );
    if let CompanionMessage::CapHit(c) = &mut cap.message {
        c.kind = rubato_protocol::CapKind::Attempts;
        c.session_id = None;
    }
    let _ = send(&mut ws, &cap).await;
    await_reason(&mut web, "cap hit").await;
    assert_eq!(progress_of(&h, &issue).await.state, ProgressState::Blocked);
}

/// A second companion, paired to alice, that will claim things that are not its own (#162).
async fn intruder(h: &Harness) -> (Uuid, Ws) {
    let (companion_id, token) = h.pair("alice").await;
    let mut ws = h.connect(&token).await;
    let mut hello = with_companion(Harness::fixture("companion_hello.json"), companion_id);
    if let CompanionMessage::Hello { user, .. } = &mut hello.message {
        *user = "alice".into();
    }
    assert!(matches!(
        send(&mut ws, &hello).await,
        ServerMessage::Welcome { .. }
    ));
    (companion_id, ws)
}

/// #162 S1: a snapshot's sessions take the pairing's companion id and user.
#[tokio::test]
async fn a_snapshot_cannot_claim_another_companion_or_user() {
    let h = harness().await;
    let (victim, token) = h.pair("m0x6A").await;
    let _victim_ws = h.connect(&token).await;
    let (alice, mut ws) = intruder(&h).await;
    let mut forged = with_companion(Harness::fixture("companion_sessions.json"), victim);
    forged.seq = 2;
    let CompanionMessage::Sessions { sessions } = &mut forged.message else {
        panic!("fixture")
    };
    let n = sessions.len();
    sessions.iter_mut().for_each(|s| s.user = "bob".into());
    assert!(matches!(
        send(&mut ws, &forged).await,
        ServerMessage::Ack { seq: 2 }
    ));
    let stored: String =
        sqlx::query_scalar("SELECT sessions FROM session_snapshots WHERE companion_id = ?")
            .bind(alice.to_string())
            .fetch_one(&h.app.db)
            .await
            .unwrap();
    let stored: Vec<rubato_protocol::SessionState> = serde_json::from_str(&stored).unwrap();
    assert_eq!(stored.len(), n);
    assert!(
        stored
            .iter()
            .all(|s| s.companion_id == alice && s.user == "alice"),
        "{stored:?}"
    );
    let ov = h.overview("m0x6A").await;
    let shown: Vec<_> = ov
        .issues
        .iter()
        .flat_map(|i| i.sessions.iter())
        .chain(ov.unpinned_sessions.iter())
        .collect();
    assert!(!shown.is_empty());
    assert!(
        shown.iter().all(|s| s.companion_id != victim),
        "nothing shows in the victim's lane: {shown:?}"
    );
    println!("checked {n} forged sessions: all under the pairing");
}

/// #162 S2: a cap hit counts only from a companion that runs the issue.
#[tokio::test]
async fn a_cap_hit_for_an_issue_this_companion_does_not_run_is_dropped() {
    let h = harness().await;
    let issue = IssueRef::new("m0x6A/rubato", 3);
    let (_victim, mut victim_ws) = ready_to_launch(&h, &issue).await;
    let r = start(&h, &issue, 3).await;
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    let (_alice, mut ws) = intruder(&h).await;

    let hit = spend_hit(&issue, 2, "s-forged", chrono::Utc::now());
    assert!(matches!(
        send(&mut ws, &hit).await,
        ServerMessage::Ack { seq: 2 }
    ));
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cap_hits")
        .fetch_one(&h.app.db)
        .await
        .unwrap();
    assert_eq!(rows, 0, "the forged hit is not stored");
    assert_ne!(progress_of(&h, &issue).await.state, ProgressState::Blocked);

    // The launch command is on the victim's socket; read it off, then the victim's own hit counts.
    let Some(Ok(Message::Text(_))) = victim_ws.next().await else {
        panic!("no launch on the victim's socket")
    };
    let hit = spend_hit(&issue, 50, "s-real", chrono::Utc::now());
    assert!(matches!(
        send(&mut victim_ws, &hit).await,
        ServerMessage::Ack { seq: 50 }
    ));
    assert_eq!(progress_of(&h, &issue).await.state, ProgressState::Blocked);
    println!("checked 2 cap hits: 1 dropped, 1 stored");
}

/// #162 S3: a launch result updates only a launch sent to this companion.
#[tokio::test]
async fn a_launch_result_for_another_companions_command_changes_nothing() {
    let h = harness().await;
    let issue = IssueRef::new("m0x6A/rubato", 3);
    let (_victim, _victim_ws) = ready_to_launch(&h, &issue).await;
    let launched: rubato_protocol::LaunchResponse =
        start(&h, &issue, 3).await.json().await.unwrap();
    let (_alice, mut ws) = intruder(&h).await;
    assert!(matches!(
        send(&mut ws, &started(2, &launched)).await,
        ServerMessage::Ack { seq: 2 }
    ));
    let result: Option<String> = sqlx::query_scalar("SELECT result FROM launches WHERE id = ?")
        .bind(launched.command.id.to_string())
        .fetch_one(&h.app.db)
        .await
        .unwrap();
    assert_eq!(result, None, "the victim's launch keeps no result");
    assert_eq!(progress_of(&h, &issue).await.state, ProgressState::Planned);
    println!("checked 1 foreign launch result: 0 rows changed");
}

/// #162 S4: a stale event is recorded under the pairing.
#[tokio::test]
async fn a_stale_event_is_recorded_under_the_pairing() {
    let h = harness().await;
    let victim = Uuid::new_v4();
    let (alice, mut ws) = intruder(&h).await;
    let stale = CompanionEnvelope {
        seq: 2,
        sent_at: chrono::Utc::now(),
        traceparent: None,
        message: CompanionMessage::Stale(rubato_protocol::StaleSession {
            companion_id: victim,
            session_id: Some("s".into()),
            issue: None,
            last_seen: chrono::Utc::now(),
            silent_for_secs: 900,
            at: chrono::Utc::now(),
        }),
    };
    assert!(matches!(
        send(&mut ws, &stale).await,
        ServerMessage::Ack { seq: 2 }
    ));
    let ids: Vec<String> = sqlx::query_scalar("SELECT companion_id FROM stale_events")
        .fetch_all(&h.app.db)
        .await
        .unwrap();
    assert_eq!(ids, vec![alice.to_string()]);
    println!("checked 1 stale event: under the pairing");
}

#[tokio::test]
async fn welcome_carries_last_seen_seq_after_reconnect() {
    let h = harness().await;
    let (companion_id, token) = h.pair("m0x6A").await;
    let mut ws = h.connect(&token).await;
    let hello = with_companion(Harness::fixture("companion_hello.json"), companion_id);
    let ServerMessage::Welcome {
        last_seen_companion_seq,
        capabilities,
        ..
    } = send(&mut ws, &hello).await
    else {
        panic!("no welcome")
    };
    assert_eq!(last_seen_companion_seq, 0, "a new pairing has seen nothing");
    // What this server takes: a companion sends a message kind only to a server that said so.
    assert_eq!(
        capabilities,
        [
            "session_messages",
            "drafts",
            "handoff_reports",
            "room_replies",
            "agent_mcp",
            "topics"
        ],
        "the Welcome names every message kind the server takes"
    );
    let mut beat = with_companion(Harness::fixture("companion_heartbeat.json"), companion_id);
    beat.seq = 7;
    assert!(matches!(
        send(&mut ws, &beat).await,
        ServerMessage::Ack { seq: 7 }
    ));
    ws.close(None).await.unwrap();
    drop(ws);

    let mut ws = h.connect(&token).await;
    let mut hello = hello;
    hello.seq = 8;
    let ServerMessage::Welcome {
        last_seen_companion_seq,
        ..
    } = send(&mut ws, &hello).await
    else {
        panic!("no welcome after reconnect")
    };
    assert_eq!(last_seen_companion_seq, 7);
}

/// Plan 29 S5, N1: a hello at a sequence number the server has already recorded is a collision.
/// It is acknowledged, not welcomed and not processed; a hello above the record is welcomed.
#[tokio::test]
async fn a_replayed_hello_is_counted_and_a_higher_one_is_welcomed() {
    let h = harness().await;
    let (companion_id, token) = h.pair("m0x6A").await;
    let mut ws = h.connect(&token).await;
    let hello = with_companion(Harness::fixture("companion_hello.json"), companion_id);
    assert_eq!(hello.seq, 1);
    assert!(matches!(
        send(&mut ws, &hello).await,
        ServerMessage::Welcome { .. }
    ));
    let beat = with_companion(Harness::fixture("companion_heartbeat.json"), companion_id);
    assert!(matches!(
        send(&mut ws, &beat).await,
        ServerMessage::Ack { seq: 2 }
    ));
    ws.close(None).await.unwrap();
    drop(ws);

    // A companion that restarted its count: the same hello again.
    let mut ws = h.connect(&token).await;
    let replayed = send(&mut ws, &hello).await;
    assert!(
        matches!(replayed, ServerMessage::Ack { seq: 1 }),
        "a replayed hello is acknowledged, not welcomed: {replayed:?}"
    );
    let events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM companion_events")
        .fetch_one(&h.app.db)
        .await
        .unwrap();
    assert_eq!(events, 2, "the replay is not recorded twice");

    let mut higher = hello;
    higher.seq = 3;
    let ServerMessage::Welcome {
        last_seen_companion_seq,
        ..
    } = send(&mut ws, &higher).await
    else {
        panic!("a hello above the record is welcomed")
    };
    assert_eq!(last_seen_companion_seq, 2);
}

fn names(calls: &[(&'static str, String)]) -> Vec<&'static str> {
    calls.iter().map(|(m, _)| *m).collect()
}

/// Wait until the fake has seen `rate_limit`, which is the last GitHub call of a poll tick.
async fn until_tick_done(github: &FakeGitHub) -> Vec<(&'static str, String)> {
    for _ in 0..200 {
        let calls = github.calls();
        if calls.iter().any(|(m, _)| *m == "rate_limit") {
            return calls;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("no poll tick within 5 s: {:?}", github.calls());
}

#[tokio::test]
async fn first_tick_reloads_then_polls() {
    // Empty database: the first tick fetches the map, then polls.
    let h = harness().await;
    h.github.with(|g| g.calls.clear());
    h.app.maps.write().await.clear();
    let (tx, rx) = tokio::sync::watch::channel(false);
    let task = tokio::spawn(tasks::run(h.app.clone(), rx));
    let calls = until_tick_done(&h.github).await;
    assert_eq!(
        names(&calls)[..2],
        ["branch_sha", "file"],
        "map first: {calls:?}"
    );
    assert_eq!(names(&calls).last(), Some(&"rate_limit"));
    tx.send(true).unwrap();
    task.await.unwrap();

    // Warm database (a map stored seconds ago): a restart still reloads on its first tick.
    let warm = AppState::new(
        h.app.db.clone(),
        h.app.config.as_ref().clone(),
        h.github.clone(),
    );
    map::warm(&warm).await.unwrap();
    assert!(
        warm.map_of(&rubato_server::kernel::tenancy::WsKey::of_default(
            rubato_protocol::DEFAULT_WORKSPACE
        ))
        .await
        .is_some(),
        "warm_map loads the stored map"
    );
    h.github.with(|g| g.calls.clear());
    let (tx, rx) = tokio::sync::watch::channel(false);
    let task = tokio::spawn(tasks::run(warm, rx));
    let calls = until_tick_done(&h.github).await;
    assert_eq!(
        names(&calls)[..2],
        ["branch_sha", "file"],
        "reload on the first tick after a restart: {calls:?}"
    );
    tx.send(true).unwrap();
    task.await.unwrap();
}

#[tokio::test]
async fn poll_makes_the_same_github_calls_per_issue() {
    let h = harness().await;
    let good = "---\nissue: m0x6A/rubato#31\n---\n## Affected parts\n| Node | Status | What changes | Seams |\n| --- | --- | --- | --- |\n| rubato-server | affected | x | server-github |\n## O-rows\n| Seam | Breaks like | Signal | Panel | Owner |\n| --- | --- | --- | --- | --- |\n| server-github | y | z | p | rubato-server |\n";
    h.github.with(|g| {
        let b = g.branches.get_mut("m0x6A/rubato").unwrap();
        b.push(("issue/31-ok".into(), "s31".into()));
        b.push(("issue/32-bad".into(), "s32".into()));
        g.files.insert(
            (
                "m0x6A/rubato".into(),
                "docs/plans/31.md".into(),
                "issue/31-ok".into(),
            ),
            good.into(),
        );
        g.files.insert(
            (
                "m0x6A/rubato".into(),
                "docs/plans/32.md".into(),
                "issue/32-bad".into(),
            ),
            "---\nissue: not an issue\n---\n".into(),
        );
        g.pulls.insert(
            ("m0x6A/rubato".into(), "issue/31-ok".into()),
            PullInfo {
                number: 41,
                open: true,
                draft: false,
                head_sha: "s31".into(),
                merged_at: None,
                updated_at: chrono::Utc::now(),
                url: "pr41".into(),
                base: None,
                title: String::new(),
                author: String::new(),
            },
        );
        g.pulls.insert(
            ("m0x6A/rubato".into(), "issue/32-bad".into()),
            PullInfo {
                number: 42,
                open: false,
                draft: false,
                head_sha: "s32".into(),
                merged_at: Some(chrono::Utc::now()),
                updated_at: chrono::Utc::now(),
                url: "pr42".into(),
                base: None,
                title: String::new(),
                author: String::new(),
            },
        );
        g.checks.insert("s31".into(), ChecksStatus::Green);
        g.open.insert(
            "m0x6A/rubato".into(),
            vec![
                open_issue(31, "ok"),
                open_issue(32, "bad"),
                open_issue(33, "none"),
            ],
        );
        g.comments.insert(
            ("m0x6A/rubato".into(), 33),
            vec![Comment {
                id: 9,
                author: "m0x6A".into(),
                author_association: "OWNER".into(),
                author_is_bot: false,
                body: "Decision: No branch yet\n\n## Context\nx\n\n## Chosen\ny\n\n## Why\nz"
                    .into(),
                created_at: chrono::Utc::now(),
                url: "c9".into(),
            }],
        );
    });
    for n in [31, 32, 33] {
        let r = h
            .http
            .post(format!("{}{}", h.url, pin_routes::PINS))
            .json(&PinRequest {
                issue: IssueRef::new("m0x6A/rubato", n),
                target: MapRef::node("rubato-server"),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 201);
    }
    h.github.with(|g| g.calls.clear());
    tasks::poll_once(&h.app).await.unwrap();
    let calls: Vec<String> = h
        .github
        .calls()
        .into_iter()
        .map(|(m, a)| format!("{m} {a}"))
        .collect();
    // Issue #49 (design 49-poll-cost S1–S4): branches and open pull requests once per repo,
    // title and state from the open listing, the plan read when the head moves, comments on the
    // full lane. Was 16 calls here (six per issue with an open pull request). Plans are read
    // at the head sha (ADR 0055).
    let expected = [
        "open_issues m0x6A/rubato",
        "branches m0x6A/rubato issue/",
        "file m0x6A/rubato docs/plans/31.md s31",
        "open_pulls m0x6A/rubato",
        "checks m0x6A/rubato s31",
        "issue_comments m0x6A/rubato#31",
        "file m0x6A/rubato docs/plans/32.md s32",
        "pull_for_branch m0x6A/rubato issue/32-bad",
        "issue_comments m0x6A/rubato#32",
        "issue_comments m0x6A/rubato#33",
        "rate_limit ",
    ];
    assert_eq!(calls, expected, "GitHub calls per issue changed");
    let ov = h.overview("m0x6A").await;
    let get = |n| ov.issues.iter().find(|i| i.issue.number == n).unwrap();
    assert_eq!(get(31).progress.state, ProgressState::InReview);
    assert_eq!(get(32).progress.state, ProgressState::Done);
    assert_eq!(get(33).decisions.len(), 1);
    // #32 merged, so it is finished and its plan makes no finding (#265); the parse failure is
    // still recorded with the plan, not skipped.
    assert!(get(32).finished && !get(32).closed);
    assert!(
        !ov.findings
            .iter()
            .any(|f| matches!(f, Finding::PlanParseError { issue, .. } if issue.number == 32)),
        "a finished issue's plan is not a finding: {:?}",
        ov.findings
    );
    let rows = rubato_server::plans::all(
        &h.app.db,
        &rubato_server::kernel::tenancy::TenantId::default_tenant(),
    )
    .await
    .unwrap();
    assert!(
        rows.iter()
            .any(|p| p.issue.number == 32 && p.parse_error.is_some()),
        "parse failure recorded, not skipped"
    );
    assert_eq!(
        get(31).title.as_deref(),
        Some("ok"),
        "title from the listing"
    );
    println!("checked {} GitHub calls over 3 issues", calls.len());

    // A fast tick after a full one: the listings and the checks of the open pull request only.
    // The merged pull request (#32) is final; no comments; the plan heads have not moved.
    let mut poller = tasks::Poller::default();
    poller.tick(&h.app, tasks::Lane::Full).await.unwrap();
    h.github.with(|g| g.calls.clear());
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    let fast: Vec<String> = h
        .github
        .calls()
        .into_iter()
        .map(|(m, a)| format!("{m} {a}"))
        .collect();
    assert_eq!(
        fast,
        [
            "open_issues m0x6A/rubato",
            "branches m0x6A/rubato issue/",
            "open_pulls m0x6A/rubato",
            "checks m0x6A/rubato s31",
            "rate_limit ",
        ],
        "a fast tick"
    );
    let ov = h.overview("m0x6A").await;
    let get = |n| ov.issues.iter().find(|i| i.issue.number == n).unwrap();
    assert_eq!(get(31).progress.state, ProgressState::InReview);
    assert_eq!(get(32).progress.state, ProgressState::Done);
    println!("checked {} GitHub calls on a fast tick", fast.len());

    // As a GitHub App installation, and only then, two more calls on a full tick: the
    // installation's repos, and its permissions (Issues: write, ADR 0025), after the listing and
    // before the issue loop.
    h.github.with(|g| {
        g.installation = Some(vec!["m0x6A/rubato".into()]);
        g.calls.clear();
    });
    tasks::poll_once(&h.app).await.unwrap();
    let calls: Vec<String> = h
        .github
        .calls()
        .into_iter()
        .map(|(m, a)| format!("{m} {a}"))
        .collect();
    // The permission read comes first, once for the pass, before any tenant's part of it
    // (plan 345); the coverage call follows the open-issues listing as before.
    let mut as_installation: Vec<&str> = expected.to_vec();
    as_installation.insert(0, "installation ");
    as_installation.insert(2, "installation_repos ");
    // #32's pull request is stored as merged by now: final, not looked up again (S5).
    as_installation.retain(|c| *c != "pull_for_branch m0x6A/rubato issue/32-bad");
    assert_eq!(
        calls, as_installation,
        "one coverage call and one permission read, installation only"
    );
    println!("checked {} GitHub calls as an installation", calls.len());
}

#[tokio::test]
async fn shutdown_ends_the_supervised_poll_task_cleanly() {
    let h = harness().await;
    let (tx, rx) = tokio::sync::watch::channel(false);
    let background = tasks::spawn(h.app.clone(), rx.clone());
    let supervised = tokio::spawn(tasks::supervise(background, rx));
    until_tick_done(&h.github).await;
    tx.send(true).unwrap();
    let r = tokio::time::timeout(std::time::Duration::from_secs(1), supervised)
        .await
        .expect("supervise returns within 1 s of shutdown");
    assert!(r.unwrap().is_ok());
}

// ----- issue #48, PR 1: open issues, pin kinds, the team record ------------------------------

fn open_issue(n: u64, title: &str) -> rubato_server::kernel::github::OpenIssueInfo {
    rubato_server::kernel::github::OpenIssueInfo {
        number: n,
        title: title.into(),
        url: format!("https://github.com/m0x6A/rubato/issues/{n}"),
        labels: vec!["enhancement".into()],
        updated_at: chrono::Utc::now(),
        ..Default::default()
    }
}

#[tokio::test]
async fn open_issues_reach_the_overview_until_they_are_pinned() {
    let h = harness().await;
    h.github.with(|g| {
        g.open.insert(
            "m0x6A/rubato".into(),
            vec![
                open_issue(47, "Show open issues"),
                open_issue(48, "Interactive map"),
            ],
        );
    });

    // Before the first listing: the repo is named, with no time and no error.
    let ov = h.overview("m0x6A").await;
    assert!(ov.backlog.issues.is_empty());
    assert_eq!(ov.backlog.repos.len(), 1);
    assert_eq!(ov.backlog.repos[0].repo, "m0x6A/rubato");
    assert!(ov.backlog.repos[0].listed_at.is_none());

    tasks::poll_once(&h.app).await.unwrap();
    let ov = h.overview("m0x6A").await;
    let numbers: Vec<u64> = ov.backlog.issues.iter().map(|i| i.issue.number).collect();
    assert_eq!(numbers, [47, 48]);
    assert_eq!(ov.backlog.issues[0].title, "Show open issues");
    assert_eq!(ov.backlog.issues[0].labels, ["enhancement"]);
    assert!(ov.backlog.repos[0].listed_at.is_some());
    assert!(
        ov.issues.is_empty(),
        "a backlog issue has no progress state"
    );

    // Pinning one moves it from the backlog to the tracked issues, as Planned.
    let r = h
        .http
        .post(format!("{}{}", h.url, pin_routes::PINS))
        .json(&PinRequest {
            issue: IssueRef::new("m0x6A/rubato", 48),
            target: MapRef::seam("web-server"),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    let ov = h.overview("m0x6A").await;
    let numbers: Vec<u64> = ov.backlog.issues.iter().map(|i| i.issue.number).collect();
    assert_eq!(numbers, [47]);
    assert_eq!(ov.issues.len(), 1);
    assert_eq!(ov.issues[0].progress.state, ProgressState::Planned);

    // A failed listing is said, with the last good time, and the rows stay.
    h.github.with(|g| {
        g.open_errors
            .insert("m0x6A/rubato".into(), "rate limited".into());
    });
    tasks::poll_once(&h.app).await.unwrap();
    let ov = h.overview("m0x6A").await;
    assert_eq!(ov.backlog.repos[0].error.as_deref(), Some("rate limited"));
    assert!(ov.backlog.repos[0].listed_at.is_some());
    assert_eq!(ov.backlog.issues.len(), 1);
}

/// ADR 0026, issue #71 PR 3: a member's `Map:` line pins its issue without a drag, a
/// non-member's only suggests, and an issue without a line gets a scored suggestion. The bodies
/// come with the listing: the GitHub calls are the same as for issues without bodies.
#[tokio::test]
async fn map_lines_place_member_issues_and_suggest_for_the_rest() {
    let with_body = |n: u64, title: &str, body: &str, association: &str| {
        rubato_server::kernel::github::OpenIssueInfo {
            body: body.into(),
            author_association: association.into(),
            author: "voice-tool".into(),
            ..open_issue(n, title)
        }
    };
    let plain = harness().await;
    plain.github.with(|g| {
        g.open.insert(
            "m0x6A/rubato".into(),
            vec![
                open_issue(71, "Voice: plan lens"),
                open_issue(72, "Voice: stranger"),
                open_issue(73, "rubato-server is slow"),
            ],
        );
    });
    tasks::poll_once(&plain.app).await.unwrap();

    let h = harness().await;
    h.github.with(|g| {
        g.open.insert(
            "m0x6A/rubato".into(),
            vec![
                with_body(
                    71,
                    "Voice: plan lens",
                    "## Summary\nx\n\nMap: seam web-server\n",
                    "MEMBER",
                ),
                with_body(72, "Voice: stranger", "Map: node web\n", "NONE"),
                open_issue(73, "rubato-server is slow"),
            ],
        );
    });
    tasks::poll_once(&h.app).await.unwrap();
    assert_eq!(
        h.github.calls(),
        plain.github.calls(),
        "placement costs no GitHub call"
    );

    let ov = h.overview("m0x6A").await;
    let tracked: Vec<u64> = ov.issues.iter().map(|i| i.issue.number).collect();
    assert_eq!(tracked, [71], "the member's line pinned #71");
    assert_eq!(ov.issues[0].progress.state, ProgressState::Planned);
    let backlog: Vec<u64> = ov.backlog.issues.iter().map(|i| i.issue.number).collect();
    assert_eq!(backlog, [72, 73]);
    let stranger = &ov.backlog.issues[0];
    assert_eq!(stranger.map_line, Some(MapRef::node("web").into()));
    assert_eq!(
        stranger.suggestion.as_ref().map(|s| s.target.clone()),
        Some(MapRef::node("web"))
    );
    let scored = &ov.backlog.issues[1];
    assert_eq!(scored.map_line, None);
    assert_eq!(
        scored
            .suggestion
            .as_ref()
            .map(|s| (s.target.clone(), s.score)),
        Some((MapRef::node("rubato-server"), 100))
    );

    // Unpinned by a person: the next tick does not pin it again.
    let r = h
        .http
        .delete(format!("{}{}", h.url, pin_routes::PINS))
        .json(&PinRequest {
            issue: IssueRef::new("m0x6A/rubato", 71),
            target: MapRef::seam("web-server"),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    tasks::poll_once(&h.app).await.unwrap();
    let ov = h.overview("m0x6A").await;
    assert!(ov.issues.is_empty(), "the unpin sticks");
}

#[tokio::test]
async fn pin_kind_must_match_id() {
    let h = harness().await;
    let pin = |target: MapRef| {
        h.http
            .post(format!("{}{}", h.url, pin_routes::PINS))
            .json(&PinRequest {
                issue: IssueRef::new("m0x6A/rubato", 48),
                target,
            })
            .send()
    };
    // `rubato-server` is a part and `web-server` a seam in docs/design/rubato-map.yml.
    let cases = [
        (MapRef::node("rubato-server"), 201),
        (MapRef::seam("web-server"), 201),
        (MapRef::seam("rubato-server"), 422),
        (MapRef::node("web-server"), 422),
        (MapRef::node("no-such-id"), 422),
    ];
    for (target, want) in &cases {
        let r = pin(target.clone()).await.unwrap();
        let status = r.status();
        let body = r.text().await.unwrap();
        assert_eq!(status.as_u16(), *want, "{target:?}: {body}");
        if *want == 422 {
            assert!(body.contains("is not"), "the answer says why: {body}");
        }
    }
    let ov = h.overview("m0x6A").await;
    assert_eq!(
        ov.issues[0].pins.len(),
        2,
        "nothing stored for the refused ones"
    );
    println!("checked {} pin requests", cases.len());
}

/// Issue #163: a pin for an issue of a repo the map does not name is refused and writes no
/// row, so the poll never reads it with the App's token; the map's repo in other case pins.
/// A pin row for such a repo (written before the check) cannot start a session either.
#[tokio::test]
async fn issues_of_repos_the_map_does_not_name_are_not_pinned_or_launched() {
    let h = harness().await;
    let pin = |repo: &str, number: u64| {
        h.http
            .post(format!("{}{}", h.url, pin_routes::PINS))
            .json(&PinRequest {
                issue: IssueRef::new(repo, number),
                target: MapRef::node("web"),
            })
            .send()
    };
    let cases = [
        ("elsewhere/secret", 1, 422),
        ("m0x6A/rubato/../../elsewhere/secret", 2, 422),
        ("M0X6A/Rubato", 3, 201),
    ];
    for (repo, number, status) in cases {
        let r = pin(repo, number).await.unwrap();
        assert_eq!(r.status(), status, "{repo}: {}", r.text().await.unwrap());
    }
    let ov = h.overview("m0x6A").await;
    assert_eq!(
        ov.issues.iter().map(|i| i.issue.number).collect::<Vec<_>>(),
        [3],
        "only the map's repo is tracked"
    );

    // An old pin row for a repo the map does not name, and a connected companion.
    sqlx::query("INSERT INTO pins (tenant_id, workspace_id, repo, number, kind, target, pinned_by, pinned_at) VALUES ('default', 'default', 'elsewhere/secret', 9, 'node', 'web', 'm0x6A', '2026-11-01T00:00:00Z')")
        .execute(&h.app.db)
        .await
        .unwrap();
    let (companion_id, token) = h.pair("m0x6A").await;
    let mut ws = h.connect(&token).await;
    let _ = send(
        &mut ws,
        &with_companion(Harness::fixture("companion_hello.json"), companion_id),
    )
    .await;
    let r = h
        .http
        .post(format!("{}{}", h.url, launch_routes::LAUNCH))
        .json(&serde_json::json!({ "issue": IssueRef::new("elsewhere/secret", 9), "slug": "x" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 422);
    assert!(
        r.text().await.unwrap().contains("not a repo the map names"),
        "the refusal names why"
    );
    let next = tokio::time::timeout(std::time::Duration::from_millis(300), ws.next()).await;
    assert!(next.is_err(), "no LaunchCommand was sent: {next:?}");
    println!("checked {} pins and 1 launch", cases.len());
}

#[tokio::test]
async fn old_mismatched_pin_still_listed() {
    let h = harness().await;
    // A pin stored before the kind check: a part's id kept as a seam.
    sqlx::query("INSERT INTO pins (tenant_id, workspace_id, repo, number, kind, target, pinned_by, pinned_at) VALUES ('default', 'default', 'm0x6A/rubato', 5, 'seam', 'rubato-server', 'm0x6A', '2026-11-01T00:00:00Z')")
        .execute(&h.app.db)
        .await
        .unwrap();
    let ov = h.overview("m0x6A").await;
    assert_eq!(ov.issues.len(), 1);
    assert_eq!(ov.issues[0].pins, vec![MapRef::seam("rubato-server")]);
}

/// A server acting as a GitHub App, with **no dev user**: the dev-user branch of `CurrentUser`
/// returns before any session lookup, so a harness with one would pass for the wrong reason.
async fn app_harness(as_app: bool) -> (String, App, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let db_url = format!("sqlite://{}/t.db?mode=rwc", tmp.path().display());
    let pool = db::connect(&db_url).await.unwrap();
    let mut cfg = Config::for_tests(db_url, "unused");
    cfg.dev_user = None;
    if as_app {
        cfg.github_app = Some(rubato_server::kernel::config::GitHubApp {
            app_id: 12,
            private_key: "unused: no call is made as the App here".into(),
        });
    }
    let github = Arc::new(FakeGitHub::new());
    let map_yaml = std::fs::read_to_string(repo_root().join("docs/design/rubato-map.yml")).unwrap();
    github.with(|g| {
        g.files.insert(
            (
                "m0x6A/rubato".into(),
                "docs/design/rubato-map.yml".into(),
                "main".into(),
            ),
            map_yaml,
        );
        g.branches.insert(
            "m0x6A/rubato".into(),
            vec![("main".into(), "mapsha1".into())],
        );
    });
    let app = AppState::new(pool, cfg, github);
    map::reload(&app).await.unwrap();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let router = app::router_before_tenants(app.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (format!("http://{addr}"), app, tmp)
}

/// Insert a web session and return its signed cookie header value.
async fn session_cookie(app: &App, login: &str, team_checked_days_ago: Option<i64>) -> String {
    let id = Uuid::new_v4().to_string();
    let checked = team_checked_days_ago
        .map(|d| (chrono::Utc::now() - chrono::Duration::days(d)).to_rfc3339());
    sqlx::query(
        "INSERT INTO web_sessions (id, login, created_at, team_checked_at) VALUES (?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(login)
    .bind(chrono::Utc::now().to_rfc3339())
    .bind(checked)
    .execute(&app.db)
    .await
    .unwrap();
    format!("rubato_session={}", app.signer.sign(&id))
}

/// Status of the three kinds of entry a session is checked on: a read, a write, the websocket.
async fn statuses(url: &str, cookie: &str) -> [u16; 3] {
    let http = reqwest::Client::new();
    let read = http
        .get(format!("{url}{}", overview_routes::OVERVIEW))
        .header("cookie", cookie)
        .send()
        .await
        .unwrap()
        .status()
        .as_u16();
    let write = http
        .post(format!("{url}{}", pin_routes::PINS))
        .header("cookie", cookie)
        .json(&PinRequest {
            issue: IssueRef::new("m0x6A/rubato", 48),
            target: MapRef::node("rubato-server"),
        })
        .send()
        .await
        .unwrap()
        .status()
        .as_u16();
    let mut req = format!(
        "ws://{}{}?t=default",
        url.trim_start_matches("http://"),
        web_routes::WEB_WS
    )
    .into_client_request()
    .unwrap();
    req.headers_mut().insert("cookie", cookie.parse().unwrap());
    let ws = match tokio_tungstenite::connect_async(req).await {
        Ok((_, response)) => response.status().as_u16(),
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => response.status().as_u16(),
        Err(e) => panic!("websocket: {e}"),
    };
    [read, write, ws]
}

/// ADR 0088: `login`, GitHub user `id`, is a member of tenant `default`, as an invite makes
/// them. The tenant is made on first use; the adapter `main` installs is installed here.
async fn invite(app: &App, login: &str, id: i64) {
    use rubato_server::tenants;
    app.set_admission(Arc::new(rubato_server::admin::Admission));
    sqlx::query(
        "INSERT INTO users (login, github_id, created_at) VALUES (?, ?, ?) \
         ON CONFLICT(login) DO UPDATE SET github_id = excluded.github_id",
    )
    .bind(login)
    .bind(id)
    .bind(chrono::Utc::now().to_rfc3339())
    .execute(&app.db)
    .await
    .unwrap();
    let now = chrono::Utc::now();
    let mut tx = app.db.begin().await.unwrap();
    let _ = tenants::create_tenant(&mut tx, "default", "Default", "test", now)
        .await
        .unwrap();
    let _ = tenants::add_member(
        &mut tx,
        "default",
        id,
        login,
        rubato_protocol::Role::Member,
        "test",
        now,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// ADR 0088 (superseding ADR 0022's team record): a session reaches a tenant only while its
/// person is a member of it, read on every request. Anyone else gets the answer for a tenant
/// that does not exist, the browser socket (`/ws/web?t=`) included (design §6.1).
#[tokio::test]
async fn a_session_reaches_a_tenant_only_while_its_person_is_a_member() {
    let (url, app, _tmp) = app_harness(true).await;
    invite(&app, "m0x6A", 100).await;
    invite(&app, "leaver", 101).await;
    sqlx::query("INSERT INTO users (login, github_id, created_at) VALUES ('outsider', 102, ?)")
        .bind(chrono::Utc::now().to_rfc3339())
        .execute(&app.db)
        .await
        .unwrap();
    let member = session_cookie(&app, "m0x6A", Some(1)).await;
    let leaver = session_cookie(&app, "leaver", Some(1)).await;
    let outsider = session_cookie(&app, "outsider", Some(1)).await;
    let never_seen = session_cookie(&app, "no-user-row", None).await;
    assert_eq!(statuses(&url, &member).await, [200, 201, 101]);
    assert_eq!(statuses(&url, &leaver).await, [200, 201, 101]);
    assert_eq!(statuses(&url, &outsider).await, [404, 404, 404]);
    assert_eq!(statuses(&url, &never_seen).await, [404, 404, 404]);
    assert_eq!(
        statuses(&url, "rubato_session=forged.sig").await,
        [401, 401, 401]
    );
    // Removed: the same session is refused from the next request on.
    let mut tx = app.db.begin().await.unwrap();
    rubato_server::tenants::remove_member(&mut tx, "default", 101)
        .await
        .unwrap()
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(statuses(&url, &leaver).await, [404, 404, 404]);
    assert_eq!(statuses(&url, &member).await, [200, 201, 101]);
    println!("checked 6 sessions on 3 entry points");
}

#[tokio::test]
async fn without_the_app_the_same_invite_rule_holds() {
    // Not a GitHub App (a personal token or none): still nobody reaches a tenant uninvited.
    let (url, app, _tmp) = app_harness(false).await;
    invite(&app, "invited", 7).await;
    let plain = session_cookie(&app, "anyone", None).await;
    let invited = session_cookie(&app, "invited", None).await;
    assert_eq!(statuses(&url, &plain).await, [404, 404, 404]);
    assert_eq!(statuses(&url, &invited).await, [200, 201, 101]);
    assert!(
        !app.github.as_person().can_write(),
        "and such a server cannot propose map changes"
    );
}

/// #169 (ADR 0064): a session ends on the server after the cookie's 30 days, member or not.
#[tokio::test]
async fn a_session_ends_after_thirty_days() {
    let (url, app, _tmp) = app_harness(false).await;
    invite(&app, "anyone", 7).await;
    let cookie_created = |days_ago: i64| {
        let app = app.clone();
        async move {
            let id = Uuid::new_v4().to_string();
            sqlx::query("INSERT INTO web_sessions (id, login, created_at) VALUES (?, ?, ?)")
                .bind(&id)
                .bind("anyone")
                .bind((chrono::Utc::now() - chrono::Duration::days(days_ago)).to_rfc3339())
                .execute(&app.db)
                .await
                .unwrap();
            format!("rubato_session={}", app.signer.sign(&id))
        }
    };
    let expired = cookie_created(31).await;
    let current = cookie_created(29).await;
    assert_eq!(statuses(&url, &expired).await, [401, 401, 401]);
    assert_eq!(statuses(&url, &current).await, [200, 201, 101]);
    println!("checked 2 sessions on 3 entry points");
}

fn layout_of(pairs: &[(&str, f64, f64)]) -> MapLayout {
    MapLayout {
        positions: pairs
            .iter()
            .map(|(id, x, y)| ((*id).to_owned(), Position { x: *x, y: *y }))
            .collect(),
        ..Default::default()
    }
}

#[tokio::test]
async fn layout_put_is_in_overview_and_notifies() {
    let h = harness().await;
    let mut web = h.web_ws().await;
    let put = |layout: MapLayout| {
        h.http
            .put(format!("{}{}", h.url, layout_routes::LAYOUT))
            .json(&layout)
            .send()
    };
    assert!(h.overview("m0x6A").await.layout.positions.is_empty());

    // One moved part: stored, every browser told, and in the next overview.
    let r = put(layout_of(&[("rubato-server", 10.5, -20.0)]))
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    await_reason(&mut web, "layout").await;
    assert_eq!(
        h.overview("m0x6A").await.layout,
        layout_of(&[("rubato-server", 10.5, -20.0)])
    );

    // A write carries only what moved: the other part's position stays.
    let r = put(layout_of(&[("web", 300.0, 40.0)])).await.unwrap();
    assert_eq!(r.status(), 204);
    // The last write wins per part.
    let r = put(layout_of(&[("rubato-server", 1.0, 2.0)]))
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    assert_eq!(
        h.overview("m0x6A").await.layout,
        layout_of(&[("rubato-server", 1.0, 2.0), ("web", 300.0, 40.0)])
    );

    // Refused whole: an id the map does not have, a seam's id, a position off the canvas.
    let refused = [
        layout_of(&[("web", 0.0, 0.0), ("no-such-part", 1.0, 1.0)]),
        layout_of(&[("web-server", 1.0, 1.0)]),
        layout_of(&[("web", 1.0e9, 0.0)]),
    ];
    for bad in &refused {
        let r = put(bad.clone()).await.unwrap();
        let status = r.status();
        let body = r.text().await.unwrap();
        assert_eq!(status, 422, "{bad:?}: {body}");
        assert!(!body.is_empty(), "the answer says why");
    }
    assert_eq!(
        h.overview("m0x6A").await.layout,
        layout_of(&[("rubato-server", 1.0, 2.0), ("web", 300.0, 40.0)]),
        "a refused write stores nothing, not even its good half"
    );

    // A row for a part the map no longer has is not served, and the next write removes it.
    sqlx::query("INSERT INTO map_layout (tenant_id, workspace_id, node_id, x, y, updated_by, updated_at) VALUES ('default', 'default', 'gone', 1, 1, 'm0x6A', '2026-11-01T00:00:00Z')")
        .execute(&h.app.db)
        .await
        .unwrap();
    assert!(
        !h.overview("m0x6A")
            .await
            .layout
            .positions
            .contains_key("gone")
    );
    put(layout_of(&[("web", 5.0, 5.0)])).await.unwrap();
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM map_layout WHERE node_id = 'gone'")
        .fetch_one(&h.app.db)
        .await
        .unwrap();
    assert_eq!(left, 0);
    println!(
        "checked 4 accepted and {} refused layout writes",
        refused.len()
    );
}

/// The By repo grouping (ADR 0068): parts relative to their box, boxes by repo; kept apart from
/// the flat map in both directions, cleared on its own route, and refused whole like the flat map.
#[tokio::test]
async fn grouped_layout_is_its_own_arrangement() {
    let h = harness().await;
    let mut web = h.web_ws().await;
    let put = |layout: MapLayout| {
        h.http
            .put(format!("{}{}", h.url, layout_routes::LAYOUT))
            .json(&layout)
            .send()
    };
    let delete = |route: &'static str| h.http.delete(format!("{}{route}", h.url)).send();
    let at = |x: f64, y: f64| Position { x, y };
    let grouped = |parts: &[(&str, f64, f64)], boxes: &[(&str, f64, f64)]| MapLayout {
        grouped: parts
            .iter()
            .map(|(id, x, y)| ((*id).to_owned(), at(*x, *y)))
            .collect(),
        boxes: boxes
            .iter()
            .map(|(id, x, y)| ((*id).to_owned(), at(*x, *y)))
            .collect(),
        ..Default::default()
    };

    // A flat position first: the grouping must never touch it.
    assert_eq!(
        put(layout_of(&[("web", 300.0, 40.0)]))
            .await
            .unwrap()
            .status(),
        204
    );
    await_reason(&mut web, "layout").await;
    let r = put(grouped(
        &[("web", 24.0, 48.0), ("github", 900.0, 10.0)],
        &[("m0x6A/rubato", -50.0, 20.0)],
    ))
    .await
    .unwrap();
    assert_eq!(r.status(), 204);
    await_reason(&mut web, "layout").await;
    let served = h.overview("m0x6A").await.layout;
    assert_eq!(
        served.positions,
        layout_of(&[("web", 300.0, 40.0)]).positions,
        "the flat map is untouched"
    );
    assert_eq!(
        served.grouped,
        grouped(&[("web", 24.0, 48.0), ("github", 900.0, 10.0)], &[]).grouped
    );
    assert_eq!(
        served.boxes,
        grouped(&[], &[("m0x6A/rubato", -50.0, 20.0)]).boxes
    );

    // Refused whole: a part the map lacks, a repo no part names (a part id is not a repo), a
    // position off the canvas; and a good entry in the same write is not stored.
    let refused = [
        grouped(&[("web", 1.0, 1.0), ("no-such-part", 1.0, 1.0)], &[]),
        grouped(&[], &[("acme/elsewhere", 0.0, 0.0)]),
        grouped(&[], &[("web", 0.0, 0.0)]),
        grouped(&[("web", 1.0e9, 0.0)], &[]),
    ];
    for bad in &refused {
        let r = put(bad.clone()).await.unwrap();
        let status = r.status();
        let body = r.text().await.unwrap();
        assert_eq!(status, 422, "{bad:?}: {body}");
        assert!(!body.is_empty(), "the answer says why");
    }
    assert_eq!(
        h.overview("m0x6A").await.layout,
        served,
        "a refused write stores nothing"
    );

    // Clearing the flat map leaves the grouping; clearing the grouping leaves the flat map.
    let removed: MapLayout = delete(layout_routes::LAYOUT)
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(removed.positions.len(), 1);
    assert!(removed.grouped.is_empty() && removed.boxes.is_empty());
    assert_eq!(h.overview("m0x6A").await.layout.grouped, served.grouped);
    assert_eq!(put(removed).await.unwrap().status(), 204, "undo");
    let removed: MapLayout = delete(layout_routes::LAYOUT_GROUPED)
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!((removed.grouped.len(), removed.boxes.len()), (2, 1));
    assert!(removed.positions.is_empty());
    let now = h.overview("m0x6A").await.layout;
    assert!(now.grouped.is_empty() && now.boxes.is_empty());
    assert_eq!(now.positions, served.positions);
    // Undo is a PUT of what was removed.
    assert_eq!(put(removed).await.unwrap().status(), 204);
    assert_eq!(h.overview("m0x6A").await.layout, served);

    // Rows for a part or repo the map no longer has are not served, and the next write drops them.
    sqlx::query("INSERT INTO map_layout_grouped (tenant_id, workspace_id, kind, id, x, y, updated_by, updated_at) VALUES ('default', 'default', 'part', 'gone', 1, 1, 'm0x6A', '2026-11-01T00:00:00Z'), ('default', 'default', 'box', 'acme/gone', 1, 1, 'm0x6A', '2026-11-01T00:00:00Z')")
        .execute(&h.app.db)
        .await
        .unwrap();
    assert_eq!(h.overview("m0x6A").await.layout, served);
    put(grouped(&[("web", 30.0, 60.0)], &[])).await.unwrap();
    let left: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM map_layout_grouped WHERE id IN ('gone', 'acme/gone')",
    )
    .fetch_one(&h.app.db)
    .await
    .unwrap();
    assert_eq!(left, 0);

    // A clear answers only with rows for parts and repos there are now, so its Undo is never
    // refused for a stale row.
    sqlx::query("INSERT INTO map_layout_grouped (tenant_id, workspace_id, kind, id, x, y, updated_by, updated_at) VALUES ('default', 'default', 'part', 'gone', 1, 1, 'm0x6A', '2026-11-01T00:00:00Z'), ('default', 'default', 'box', 'acme/gone', 1, 1, 'm0x6A', '2026-11-01T00:00:00Z')")
        .execute(&h.app.db)
        .await
        .unwrap();
    let removed: MapLayout = delete(layout_routes::LAYOUT_GROUPED)
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!removed.grouped.contains_key("gone") && !removed.boxes.contains_key("acme/gone"));
    assert!(removed.grouped.contains_key("web"));
    assert_eq!(
        put(removed).await.unwrap().status(),
        204,
        "undo is accepted"
    );
    println!(
        "checked 3 accepted and {} refused grouped writes, 3 clears",
        refused.len()
    );
}

#[tokio::test]
async fn layout_delete_returns_removed_positions() {
    let h = harness().await;
    let mut web = h.web_ws().await;
    let url = format!("{}{}", h.url, layout_routes::LAYOUT);
    let stored = layout_of(&[("rubato-server", 10.0, 20.0), ("web", 30.0, 40.0)]);
    let r = h.http.put(&url).json(&stored).send().await.unwrap();
    assert_eq!(r.status(), 204);
    await_reason(&mut web, "layout").await;

    // Auto-arrange: everything is removed for the team, and the answer is what was removed.
    let r = h.http.delete(&url).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let removed: MapLayout = r.json().await.unwrap();
    assert_eq!(removed, stored);
    await_reason(&mut web, "layout").await;
    assert!(h.overview("m0x6A").await.layout.positions.is_empty());

    // Undo is a PUT of the answer.
    let r = h.http.put(&url).json(&removed).send().await.unwrap();
    assert_eq!(r.status(), 204);
    assert_eq!(h.overview("m0x6A").await.layout, stored);

    // Clearing an empty layout is not an error.
    h.http.delete(&url).send().await.unwrap();
    let r = h.http.delete(&url).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert!(
        r.json::<MapLayout>().await.unwrap().positions.is_empty(),
        "nothing left to remove"
    );
}

impl Harness {
    /// A queue write as `user`: the status and the body.
    async fn queue(
        &self,
        method: reqwest::Method,
        user: &str,
        body: serde_json::Value,
    ) -> (u16, String) {
        let r = self
            .http
            .request(method, format!("{}{}", self.url, queue_routes::QUEUE))
            .header("x-rubato-dev-user", user)
            .json(&body)
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.text().await.unwrap())
    }

    /// The numbers queued on a companion, in order, as everyone sees them.
    async fn queued(&self, companion_id: Uuid) -> Vec<u64> {
        self.overview("m0x6A")
            .await
            .queue
            .iter()
            .filter(|q| q.companion_id == companion_id)
            .map(|q| q.issue.number)
            .collect()
    }
}

fn queue_body(companion_id: Uuid, number: u64) -> serde_json::Value {
    serde_json::json!({ "issue": { "repo": "m0x6A/rubato", "number": number }, "companion_id": companion_id })
}

#[tokio::test]
async fn queue_add_reorder_remove() {
    use reqwest::Method;
    let h = harness().await;
    let mut web = h.web_ws().await;
    let (lane, _token) = h.pair("m0x6A").await;
    assert!(h.overview("m0x6A").await.queue.is_empty());

    // Add three; adding one twice changes nothing.
    for n in [5, 6, 7, 6] {
        let (status, body) = h.queue(Method::POST, "m0x6A", queue_body(lane, n)).await;
        assert_eq!(status, 201, "{body}");
    }
    await_reason(&mut web, "queue").await;
    assert_eq!(h.queued(lane).await, [5, 6, 7]);
    let ov = h.overview("alice").await;
    assert_eq!(ov.queue.len(), 3, "everyone sees every queue");
    assert_eq!(ov.queue[0].queued_by, "m0x6A");
    assert_eq!(
        ov.queue.iter().map(|q| q.position).collect::<Vec<_>>(),
        [0, 1, 2]
    );
    // An issue nobody pinned can be queued; it is not a tracked issue and has no progress.
    assert!(ov.issues.is_empty());

    // Reorder with the full order of the lane.
    let order = |numbers: &[u64]| {
        serde_json::json!({
            "companion_id": lane,
            "issues": numbers.iter().map(|n| serde_json::json!({ "repo": "m0x6A/rubato", "number": n })).collect::<Vec<_>>(),
        })
    };
    let (status, body) = h.queue(Method::PUT, "m0x6A", order(&[7, 5, 6])).await;
    assert_eq!(status, 204, "{body}");
    assert_eq!(h.queued(lane).await, [7, 5, 6]);
    // An order that drops or adds an entry is refused: a reorder never deletes what another
    // tab added.
    for stale in [order(&[7, 5]), order(&[7, 5, 6, 8]), order(&[7, 7, 5])] {
        let (status, body) = h.queue(Method::PUT, "m0x6A", stale).await;
        assert_eq!(status, 409, "{body}");
        assert!(body.contains("differs"), "{body}");
    }
    assert_eq!(h.queued(lane).await, [7, 5, 6]);

    // Remove one; the rest close up. Removing it again is 404.
    let (status, _) = h.queue(Method::DELETE, "m0x6A", queue_body(lane, 5)).await;
    assert_eq!(status, 204);
    assert_eq!(h.queued(lane).await, [7, 6]);
    assert_eq!(
        h.overview("m0x6A")
            .await
            .queue
            .iter()
            .map(|q| q.position)
            .collect::<Vec<_>>(),
        [0, 1]
    );
    let (status, _) = h.queue(Method::DELETE, "m0x6A", queue_body(lane, 5)).await;
    assert_eq!(status, 404);

    // A lane holds at most 50.
    for n in 100..148 {
        let (status, body) = h.queue(Method::POST, "m0x6A", queue_body(lane, n)).await;
        assert_eq!(status, 201, "{n}: {body}");
    }
    let (status, body) = h.queue(Method::POST, "m0x6A", queue_body(lane, 999)).await;
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("50"), "{body}");
    println!("checked 53 adds, 4 reorders, 2 removes");
}

#[tokio::test]
async fn queue_refuses_another_users_and_revoked_companions() {
    use reqwest::Method;
    let h = harness().await;
    let (mine, _t1) = h.pair("m0x6A").await;
    let (alices, _t2) = h.pair("alice").await;
    let (status, _) = h.queue(Method::POST, "alice", queue_body(alices, 1)).await;
    assert_eq!(status, 201);
    let order = |c: Uuid| serde_json::json!({ "companion_id": c, "issues": [{ "repo": "m0x6A/rubato", "number": 1 }] });

    // m0x6A on alice's lane: all three methods are forbidden, and nothing changes.
    let attempts = [
        (Method::POST, queue_body(alices, 2)),
        (Method::PUT, order(alices)),
        (Method::DELETE, queue_body(alices, 1)),
    ];
    for (method, body) in &attempts {
        let (status, text) = h.queue(method.clone(), "m0x6A", body.clone()).await;
        assert_eq!(status, 403, "{method}: {text}");
    }
    assert_eq!(h.queued(alices).await, [1]);
    // A companion nobody has is refused the same way, not revealed as missing.
    let (status, _) = h
        .queue(Method::POST, "m0x6A", queue_body(Uuid::new_v4(), 2))
        .await;
    assert_eq!(status, 403);

    // My own lane, then revoked: its entries are no longer shown and it takes no writes.
    let (status, _) = h.queue(Method::POST, "m0x6A", queue_body(mine, 3)).await;
    assert_eq!(status, 201);
    let r = h
        .http
        .delete(format!("{}{}/{}", h.url, pr::PAIRINGS, mine))
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
    assert!(
        h.queued(mine).await.is_empty(),
        "a revoked lane shows no queue"
    );
    for (method, body) in [
        (Method::POST, queue_body(mine, 4)),
        (
            Method::PUT,
            serde_json::json!({ "companion_id": mine, "issues": [{ "repo": "m0x6A/rubato", "number": 3 }] }),
        ),
        (Method::DELETE, queue_body(mine, 3)),
    ] {
        let (status, text) = h.queue(method.clone(), "m0x6A", body).await;
        assert_eq!(status, 403, "{method}: {text}");
    }
    // The next accepted queue write clears the revoked lane's rows.
    let (status, _) = h.queue(Method::POST, "alice", queue_body(alices, 9)).await;
    assert_eq!(status, 201);
    let left: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM companion_queue WHERE companion_id = ?")
            .bind(mine.to_string())
            .fetch_one(&h.app.db)
            .await
            .unwrap();
    assert_eq!(left, 0);
    println!("checked 7 refused queue writes");
}

#[tokio::test]
async fn queue_entry_leaves_on_started_and_stays_on_refused() {
    use reqwest::Method;
    let h = harness().await;
    let issue = IssueRef::new("m0x6A/rubato", 3);
    let (lane, mut ws) = ready_to_launch(&h, &issue).await;
    let (status, _) = h.queue(Method::POST, "m0x6A", queue_body(lane, 3)).await;
    assert_eq!(status, 201);
    let before = progress_of(&h, &issue).await;

    // Start from the queue: the web sends only the issue and the lane's companion.
    let launch = |h: &Harness| {
        h.http
            .post(format!("{}{}", h.url, launch_routes::LAUNCH))
            .json(&serde_json::json!({ "issue": issue, "companion_id": lane }))
            .send()
    };
    let command_id = |t: String| {
        let env: ServerEnvelope = serde_json::from_str(&t).unwrap();
        let ServerMessage::Launch(cmd) = env.message else {
            panic!("{:?}", env.message)
        };
        cmd.id
    };
    assert_eq!(launch(&h).await.unwrap().status(), 200);
    let Some(Ok(Message::Text(t))) = ws.next().await else {
        panic!("no launch on the socket")
    };
    let first = command_id(t.to_string());
    assert_eq!(
        h.queued(lane).await,
        [3],
        "sent, not yet started: still queued"
    );

    // The companion refuses: the entry stays, with the reason, and progress is what it was.
    let refused = CompanionEnvelope {
        seq: 30,
        sent_at: chrono::Utc::now(),
        traceparent: None,
        message: CompanionMessage::Launch(rubato_protocol::LaunchResult::Refused {
            command_id: first,
            reason: rubato_protocol::RefusalReason::MissingDependency,
            detail: "tmux 3.7 is needed".into(),
            at: chrono::Utc::now(),
        }),
    };
    send(&mut ws, &refused).await;
    let ov = h.overview("m0x6A").await;
    assert_eq!(ov.queue.len(), 1);
    assert_eq!(
        ov.queue[0].last_start_error.as_deref(),
        Some("missing_dependency: tmux 3.7 is needed")
    );
    assert_eq!(progress_of(&h, &issue).await.state, before.state);

    // The second start is reported as started: the entry leaves the queue.
    assert_eq!(launch(&h).await.unwrap().status(), 200);
    let Some(Ok(Message::Text(t))) = ws.next().await else {
        panic!("no second launch on the socket")
    };
    let started = CompanionEnvelope {
        seq: 31,
        sent_at: chrono::Utc::now(),
        traceparent: None,
        message: CompanionMessage::Launch(rubato_protocol::LaunchResult::Started {
            command_id: command_id(t.to_string()),
            session_id: Uuid::new_v4(),
            worktree: "/w".into(),
            tmux_session: "s".into(),
            at: chrono::Utc::now(),
            draft_restored: false,
            restore_skipped: None,
        }),
    };
    send(&mut ws, &started).await;
    assert!(h.queued(lane).await.is_empty());
}

fn draft_node(id: &str) -> serde_json::Value {
    serde_json::json!({ "id": id, "kind": "context" })
}

fn draft_seam(id: &str, from: &str, to: &str, owner: &str) -> serde_json::Value {
    serde_json::json!({ "id": id, "from": from, "to": to, "owner": owner })
}

impl Harness {
    /// Add one operation to the draft as `user`: the status and the body.
    async fn draft_op(&self, user: &str, op: &str, body: serde_json::Value) -> (u16, String) {
        let mut req = body;
        req["op"] = op.into();
        req["op_id"] = Uuid::new_v4().to_string().into();
        let r = self
            .http
            .post(format!("{}{}", self.url, draft_routes::DRAFT_OPS))
            .header("x-rubato-dev-user", user)
            .json(&req)
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.text().await.unwrap())
    }

    async fn draft_post(&self, route: &str) -> (u16, String) {
        let r = self
            .http
            .post(format!("{}{route}", self.url))
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.text().await.unwrap())
    }

    async fn draft(&self) -> rubato_protocol::MapDraft {
        self.overview("m0x6A").await.draft
    }
}

#[tokio::test]
async fn draft_ops_build_a_preview() {
    let h = harness().await;
    let mut web = h.web_ws().await;
    assert!(h.draft().await.ops.is_empty());
    assert!(h.draft().await.preview.is_none());

    // Add a part, describe it, join it to the server with a seam, give the seam a flow and a
    // description, then change an existing seam. Two people, one draft. (Every merged seam is a
    // step of a scenario, so removing one is refused below; ADR 0024.)
    let mut described = draft_node("billing");
    described["description"] = "Invoices and payments.".into();
    let mut seam = draft_seam("server-billing", "rubato-server", "billing", "billing");
    seam["description"] = "The server asks billing what an issue cost.".into();
    seam["flows"] = serde_json::json!([{ "kind": "data", "from": "billing", "to": "rubato-server", "carries": "cost per issue" }]);
    let mut plan_seam = serde_json::to_value(
        h.overview("m0x6A")
            .await
            .map
            .map
            .seam("skill-plan-file")
            .unwrap(),
    )
    .unwrap();
    plan_seam["description"] = "The skill writes the plan.".into();
    let steps = [
        (
            "m0x6A",
            "add_node",
            serde_json::json!({ "node": draft_node("billing") }),
        ),
        (
            "alice",
            "update_node",
            serde_json::json!({ "node": described }),
        ),
        (
            "m0x6A",
            "add_seam",
            serde_json::json!({ "seam": draft_seam("server-billing", "rubato-server", "billing", "billing") }),
        ),
        ("alice", "update_seam", serde_json::json!({ "seam": seam })),
        (
            "m0x6A",
            "update_seam",
            serde_json::json!({ "seam": plan_seam }),
        ),
    ];
    for (user, op, body) in &steps {
        let (status, text) = h.draft_op(user, op, body.clone()).await;
        assert_eq!(status, 201, "{op}: {text}");
    }
    await_reason(&mut web, "draft").await;

    let draft = h.draft().await;
    assert_eq!(draft.ops.len(), 5);
    assert_eq!(
        draft
            .ops
            .iter()
            .map(|o| o.author.as_str())
            .collect::<Vec<_>>(),
        ["m0x6A", "alice", "m0x6A", "alice", "m0x6A"]
    );
    assert!(draft.ops.iter().all(|o| o.stale.is_none()));
    assert!(draft.proposal.is_none());
    let preview = draft
        .preview
        .expect("a preview while the draft has operations");
    assert_eq!(
        preview.node("billing").unwrap().description.as_deref(),
        Some("Invoices and payments.")
    );
    let s = preview.seam("server-billing").unwrap();
    assert_eq!(s.flows.len(), 1);
    assert_eq!(
        s.description.as_deref(),
        Some("The server asks billing what an issue cost.")
    );
    assert_eq!(
        preview
            .seam("skill-plan-file")
            .unwrap()
            .description
            .as_deref(),
        Some("The skill writes the plan.")
    );
    assert_eq!(preview.validate(), Ok(()));
    // The merged map is untouched: the draft is an overlay.
    let ov = h.overview("m0x6A").await;
    assert!(ov.map.map.node("billing").is_none());
    assert_ne!(
        ov.map
            .map
            .seam("skill-plan-file")
            .unwrap()
            .description
            .as_deref(),
        Some("The skill writes the plan.")
    );

    // An invalid operation says why and stores nothing; so does one that conflicts with an
    // earlier operation of the draft.
    let refused = [
        (
            "add_node",
            serde_json::json!({ "node": draft_node("billing") }),
            "already exists",
        ),
        (
            "add_seam",
            serde_json::json!({ "seam": draft_seam("web-nowhere", "web", "nowhere", "web") }),
            "unknown node",
        ),
        (
            "remove_node",
            serde_json::json!({ "id": "billing" }),
            "still an end of server-billing",
        ),
        (
            "remove_seam",
            serde_json::json!({ "id": "skill-plan-file" }),
            "scenario \"plan-comes-back\" step 2 names unknown seam \"skill-plan-file\"",
        ),
    ];
    for (op, body, word) in &refused {
        let (status, text) = h.draft_op("m0x6A", op, body.clone()).await;
        assert_eq!(status, 422, "{op}: {text}");
        assert!(text.contains(word), "{op}: {text}");
    }
    assert_eq!(h.draft().await.ops.len(), 5);

    // A draft part can be placed on the shared layout; an id in neither map nor draft cannot.
    let put = |id: &str| {
        h.http
            .put(format!("{}{}", h.url, layout_routes::LAYOUT))
            .json(&layout_of(&[(id, 40.0, 50.0)]))
            .send()
    };
    assert_eq!(put("billing").await.unwrap().status(), 204);
    assert_eq!(put("no-such-part").await.unwrap().status(), 422);
    assert!(
        h.overview("m0x6A")
            .await
            .layout
            .positions
            .contains_key("billing")
    );

    // The same request sent twice (a retry) adds the operation once.
    let again = serde_json::json!({ "op": "add_node", "op_id": Uuid::new_v4(), "node": draft_node("ledger") });
    for _ in 0..2 {
        let r = h
            .http
            .post(format!("{}{}", h.url, draft_routes::DRAFT_OPS))
            .json(&again)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 201);
    }
    assert_eq!(h.draft().await.ops.len(), 6);
    println!(
        "checked 6 accepted and {} refused draft operations",
        refused.len()
    );
}

#[tokio::test]
async fn draft_remove_with_pins_is_409() {
    let h = harness().await;
    for (n, target) in [
        (7, MapRef::node("plan-check")),
        (8, MapRef::seam("web-server")),
    ] {
        let r = h
            .http
            .post(format!("{}{}", h.url, pin_routes::PINS))
            .json(&PinRequest {
                issue: IssueRef::new("m0x6A/rubato", n),
                target,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 201);
    }
    let (status, text) = h
        .draft_op(
            "m0x6A",
            "remove_seam",
            serde_json::json!({ "id": "web-server" }),
        )
        .await;
    assert_eq!(status, 409, "{text}");
    assert!(
        text.contains("m0x6A/rubato#8"),
        "the answer names the issue: {text}"
    );
    let (status, text) = h
        .draft_op(
            "m0x6A",
            "remove_node",
            serde_json::json!({ "id": "plan-check" }),
        )
        .await;
    assert_eq!(status, 409, "{text}");
    assert!(text.contains("m0x6A/rubato#7"), "{text}");
    assert!(h.draft().await.ops.is_empty());
    // A seam nobody pinned but a scenario steps over cannot go either; the answer names the
    // scenario (ADR 0024).
    let (status, text) = h
        .draft_op(
            "m0x6A",
            "remove_seam",
            serde_json::json!({ "id": "skill-plan-file" }),
        )
        .await;
    assert_eq!(status, 422, "{text}");
    assert!(text.contains("scenario \"plan-comes-back\""), "{text}");
    // A seam nobody pinned and no scenario uses can go.
    let (status, text) = h
        .draft_op(
            "m0x6A",
            "add_seam",
            serde_json::json!({ "seam": draft_seam("web-plan-check", "web", "plan-check", "web") }),
        )
        .await;
    assert_eq!(status, 201, "{text}");
    let (status, text) = h
        .draft_op(
            "m0x6A",
            "remove_seam",
            serde_json::json!({ "id": "web-plan-check" }),
        )
        .await;
    assert_eq!(status, 201, "{text}");
}

#[tokio::test]
async fn draft_ids_cannot_be_pinned() {
    let h = harness().await;
    let (status, _) = h
        .draft_op(
            "m0x6A",
            "add_node",
            serde_json::json!({ "node": draft_node("billing") }),
        )
        .await;
    assert_eq!(status, 201);
    let (status, _) = h
        .draft_op(
            "m0x6A",
            "add_seam",
            serde_json::json!({ "seam": draft_seam("web-billing", "web", "billing", "billing") }),
        )
        .await;
    assert_eq!(status, 201);
    for target in [MapRef::node("billing"), MapRef::seam("web-billing")] {
        let r = h
            .http
            .post(format!("{}{}", h.url, pin_routes::PINS))
            .json(&PinRequest {
                issue: IssueRef::new("m0x6A/rubato", 48),
                target: target.clone(),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 422, "{target:?} is a draft id, not a map id");
    }
    assert!(h.overview("m0x6A").await.issues.is_empty());
}

#[tokio::test]
async fn removing_an_operation_marks_dependants_stale() {
    let h = harness().await;
    h.draft_op(
        "m0x6A",
        "add_node",
        serde_json::json!({ "node": draft_node("billing") }),
    )
    .await;
    h.draft_op(
        "alice",
        "add_seam",
        serde_json::json!({ "seam": draft_seam("web-billing", "web", "billing", "billing") }),
    )
    .await;
    h.draft_op(
        "alice",
        "add_node",
        serde_json::json!({ "node": draft_node("ledger") }),
    )
    .await;
    let draft = h.draft().await;
    let first = draft.ops[0].seq;

    // Alice removes m0x6A's operation: anyone may. The seam that needed the part no longer
    // applies and says why; the unrelated part still does.
    let r = h
        .http
        .delete(format!("{}{}/{first}", h.url, draft_routes::DRAFT_OPS))
        .header("x-rubato-dev-user", "alice")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    let draft = h.draft().await;
    assert_eq!(draft.ops.len(), 2);
    let stale = draft.ops[0].stale.as_deref().expect("the seam is stale");
    assert!(stale.contains("billing"), "{stale}");
    assert!(draft.ops[1].stale.is_none());
    let preview = draft.preview.unwrap();
    assert!(
        preview.seam("web-billing").is_none(),
        "a stale operation is not in the preview"
    );
    assert!(preview.node("ledger").is_some());
    // Removing it again is 404.
    let r = h
        .http
        .delete(format!("{}{}/{first}", h.url, draft_routes::DRAFT_OPS))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
}

#[tokio::test]
async fn discard_then_undo_restores_every_operation_and_author() {
    let h = harness().await;
    h.draft_op(
        "m0x6A",
        "add_node",
        serde_json::json!({ "node": draft_node("billing") }),
    )
    .await;
    h.draft_op(
        "alice",
        "add_seam",
        serde_json::json!({ "seam": draft_seam("web-billing", "web", "billing", "billing") }),
    )
    .await;
    let before = h.draft().await;
    assert!(!before.can_restore);

    let (status, _) = h.draft_post(draft_routes::DRAFT_DISCARD).await;
    assert_eq!(status, 200);
    let emptied = h.draft().await;
    assert!(emptied.ops.is_empty() && emptied.preview.is_none());
    assert!(emptied.can_restore, "Undo is offered to everyone");

    let (status, _) = h.draft_post(draft_routes::DRAFT_RESTORE).await;
    assert_eq!(status, 200);
    let after = h.draft().await;
    assert_eq!(
        after.ops, before.ops,
        "every operation, author, time and place"
    );
    assert!(!after.can_restore);

    // Discard, then a new operation: the discarded draft can no longer come back.
    h.draft_post(draft_routes::DRAFT_DISCARD).await;
    h.draft_op(
        "m0x6A",
        "add_node",
        serde_json::json!({ "node": draft_node("ledger") }),
    )
    .await;
    let (status, text) = h.draft_post(draft_routes::DRAFT_RESTORE).await;
    assert_eq!(status, 409, "{text}");
    assert_eq!(h.draft().await.ops.len(), 1);
    // With nothing discarded at all, restore is 409 too.
    let (status, _) = h.draft_post(draft_routes::DRAFT_RESTORE).await;
    assert_eq!(status, 409);
}

#[tokio::test]
async fn discard_is_409_while_proposing() {
    let h = harness().await;
    h.draft_op(
        "m0x6A",
        "add_node",
        serde_json::json!({ "node": draft_node("billing") }),
    )
    .await;
    // A proposal exists (written as the propose route writes it).
    sqlx::query("INSERT INTO map_proposal (tenant_id, workspace_id, branch, base_sha, file_hash, last_seq, state, state_since, proposed_by) VALUES ('default', 'default', 'map/draft-1', 'a', 'b', 1, 'opening', '2026-11-11T00:00:00Z', 'm0x6A')")
        .execute(&h.app.db)
        .await
        .unwrap();
    let (status, text) = h.draft_post(draft_routes::DRAFT_DISCARD).await;
    assert_eq!(status, 409, "{text}");
    assert!(text.contains("Withdraw"), "{text}");
    // Nor does it take operations or removals.
    let (status, _) = h
        .draft_op(
            "m0x6A",
            "add_node",
            serde_json::json!({ "node": draft_node("ledger") }),
        )
        .await;
    assert_eq!(status, 409);
    let seq = h.draft().await.ops[0].seq;
    let r = h
        .http
        .delete(format!("{}{}/{seq}", h.url, draft_routes::DRAFT_OPS))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 409);
    let draft = h.draft().await;
    assert_eq!(draft.ops.len(), 1);
    assert_eq!(
        draft.proposal.map(|p| p.state),
        Some(rubato_protocol::ProposalState::Opening)
    );
}

const MAP_PATH: &str = "docs/design/rubato-map.yml";

impl Harness {
    /// A draft of two operations by two people, with GitHub writes turned on.
    async fn drafted(&self) {
        self.github.with(|g| g.writes = true);
        let (status, text) = self
            .draft_op(
                "m0x6A",
                "add_node",
                serde_json::json!({ "node": draft_node("billing") }),
            )
            .await;
        assert_eq!(status, 201, "{text}");
        let (status, text) = self
            .draft_op(
                "alice",
                "add_seam",
                serde_json::json!({ "seam": draft_seam("server-billing", "rubato-server", "billing", "billing") }),
            )
            .await;
        assert_eq!(status, 201, "{text}");
    }

    fn write_calls(&self) -> Vec<&'static str> {
        const WRITES: [&str; 5] = [
            "create_ref",
            "put_file",
            "create_pull",
            "close_pull",
            "delete_ref",
        ];
        self.github
            .calls()
            .into_iter()
            .map(|(name, _)| name)
            .filter(|n| WRITES.contains(n))
            .collect()
    }

    fn call_args(&self, name: &str) -> Vec<String> {
        self.github
            .calls()
            .into_iter()
            .filter(|(n, _)| *n == name)
            .map(|(_, args)| args)
            .collect()
    }

    async fn proposal_state(&self) -> Option<rubato_protocol::ProposalState> {
        self.draft().await.proposal.map(|p| p.state)
    }
}

#[tokio::test]
async fn propose_opens_one_pr_and_freezes_the_draft() {
    use rubato_protocol::ProposalState;
    let h = harness().await;
    h.drafted().await;
    let mut web = h.web_ws().await;

    let (status, text) = h.draft_post(draft_routes::DRAFT_PROPOSE).await;
    assert_eq!(status, 200, "{text}");
    await_reason(&mut web, "draft").await;
    let draft = h.draft().await;
    let p = draft.proposal.clone().expect("a proposal");
    assert_eq!(p.state, ProposalState::Proposed);
    assert_eq!(p.proposed_by, "m0x6A");
    assert!(p.branch.starts_with("map/draft-"), "{}", p.branch);
    assert_eq!(p.pr_number, Some(101));
    assert_eq!(
        p.pr_url.as_deref(),
        Some("https://github.com/m0x6A/rubato/pull/101")
    );
    assert_eq!(draft.ops.len(), 2, "the operations stay, frozen");

    // The branch starts at the map branch's head; one commit rewrites the map file; one pull
    // request into the map branch, whose body lists each operation with its author.
    assert_eq!(h.write_calls(), ["create_ref", "put_file", "create_pull"]);
    assert_eq!(
        h.call_args("create_ref"),
        [format!("m0x6A/rubato {} mapsha1", p.branch)]
    );
    let committed = h
        .github
        .file("m0x6A/rubato", MAP_PATH, &p.branch)
        .await
        .unwrap()
        .expect("the file on the proposal's branch");
    let proposed: rubato_protocol::SystemMap = serde_yaml_ng::from_str(&committed).unwrap();
    assert!(proposed.node("billing").is_some());
    assert_eq!(proposed.seam("server-billing").unwrap().owner, "billing");
    assert_eq!(proposed.validate(), Ok(()));
    assert_eq!(proposed.nodes.len(), 15, "everything else is kept");
    let pull = &h.call_args("create_pull")[0];
    assert!(
        pull.starts_with(&format!("m0x6A/rubato {} main Map: 2 changes", p.branch)),
        "{pull}"
    );
    assert!(
        pull.contains("| 1 | `add part billing` | `m0x6A` |"),
        "{pull}"
    );
    assert!(
        pull.contains("| 2 | `add seam server-billing (rubato-server to billing)` | `alice` |"),
        "{pull}"
    );
    assert!(
        !pull.contains('@'),
        "no login is written as a mention: {pull}"
    );

    // Frozen for everyone: operations, removals and discard answer 409.
    let (status, text) = h
        .draft_op(
            "alice",
            "add_node",
            serde_json::json!({ "node": draft_node("ledger") }),
        )
        .await;
    assert_eq!(status, 409, "{text}");
    assert_eq!(h.draft_post(draft_routes::DRAFT_DISCARD).await.0, 409);

    // Asked again, the answer is the same proposal; nothing more is written.
    let (status, text) = h.draft_post(draft_routes::DRAFT_PROPOSE).await;
    assert_eq!(status, 200, "{text}");
    assert_eq!(h.write_calls(), ["create_ref", "put_file", "create_pull"]);

    // The proposed file is also offered as text.
    let yaml = h
        .http
        .get(format!("{}{}", h.url, draft_routes::DRAFT_YAML))
        .send()
        .await
        .unwrap();
    assert_eq!(yaml.status(), 200);
    assert_eq!(yaml.text().await.unwrap(), committed);
    // With `?base=true`: the loaded map written the same way, to compare the proposal with.
    let base = h
        .http
        .get(format!("{}{}?base=true", h.url, draft_routes::DRAFT_YAML))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(!base.contains("billing") && committed.contains("billing"));
    assert!(base.contains("rubato-server"));
}

#[tokio::test]
async fn propose_twice_resumes_and_opens_one_pr() {
    use rubato_protocol::ProposalState;
    let h = harness().await;
    h.drafted().await;
    h.github.with(|g| {
        g.fail_write = Some(("put_file", "Resource not accessible by integration".into()))
    });

    // The write of the file fails: 502 naming the step, and the draft is frozen in opening.
    let (status, text) = h.draft_post(draft_routes::DRAFT_PROPOSE).await;
    assert_eq!(status, 502, "{text}");
    assert!(text.contains("step contents"), "{text}");
    assert!(
        text.contains("Resource not accessible by integration"),
        "{text}"
    );
    assert!(text.contains("Propose again resumes"), "{text}");
    assert_eq!(h.proposal_state().await, Some(ProposalState::Opening));
    let (status, _) = h
        .draft_op(
            "m0x6A",
            "add_node",
            serde_json::json!({ "node": draft_node("ledger") }),
        )
        .await;
    assert_eq!(status, 409, "opening is frozen too");
    let branch = h.draft().await.proposal.unwrap().branch;

    // Propose again resumes on the same branch and opens the one pull request.
    h.github.with(|g| g.fail_write = None);
    let (status, text) = h.draft_post(draft_routes::DRAFT_PROPOSE).await;
    assert_eq!(status, 200, "{text}");
    let p = h.draft().await.proposal.unwrap();
    assert_eq!(p.state, ProposalState::Proposed);
    assert_eq!(p.branch, branch, "the same branch, not a second one");
    assert_eq!(
        h.write_calls(),
        [
            "create_ref",
            "put_file",
            "create_ref",
            "put_file",
            "create_pull"
        ],
        "the branch that exists is reused, and there is one pull request"
    );
    assert!(
        h.call_args("create_ref")
            .iter()
            .all(|a| a.ends_with("mapsha1"))
    );
}

async fn assert_draft_unchanged(h: &Harness, before: &rubato_protocol::MapDraft, what: &str) {
    let now = h.draft().await;
    assert_eq!(now.ops, before.ops, "{what}: the operations are kept");
    assert!(now.proposal.is_none(), "{what}: still editable");
}

#[tokio::test]
async fn propose_refusals_keep_the_draft() {
    use rubato_protocol::ProposalState;
    let h = harness().await;
    h.drafted().await;
    let before = h.draft().await;
    let original = h
        .github
        .file("m0x6A/rubato", MAP_PATH, "main")
        .await
        .unwrap()
        .unwrap();
    let propose = || h.draft_post(draft_routes::DRAFT_PROPOSE);

    // A connection that cannot write (a personal token, or none).
    h.github.with(|g| g.writes = false);
    let (status, text) = propose().await;
    assert_eq!(status, 409, "{text}");
    assert!(
        text.contains("cannot write to GitHub") && text.contains("Copy YAML"),
        "{text}"
    );
    assert_draft_unchanged(&h, &before, "cannot write").await;
    h.github.with(|g| g.writes = true);

    // The map file on the map branch is not the one that is loaded.
    h.github.with(|g| {
        g.files.insert(
            ("m0x6A/rubato".into(), MAP_PATH.into(), "main".into()),
            format!("{original}\n# changed by hand\n"),
        );
    });
    let (status, text) = propose().await;
    assert_eq!(status, 409, "{text}");
    assert!(text.contains("Reload the map first"), "{text}");
    assert_draft_unchanged(&h, &before, "map changed").await;
    h.github.with(|g| {
        g.files.insert(
            ("m0x6A/rubato".into(), MAP_PATH.into(), "main".into()),
            original.clone(),
        );
    });

    // An operation that no longer applies: named, so it can be removed first.
    let first = before.ops[0].seq;
    let removed = h
        .http
        .delete(format!("{}{}/{first}", h.url, draft_routes::DRAFT_OPS))
        .send()
        .await
        .unwrap();
    assert_eq!(removed.status(), 204);
    let (status, text) = propose().await;
    assert_eq!(status, 409, "{text}");
    assert!(
        text.contains("add seam server-billing") && text.contains("no longer applies"),
        "{text}"
    );
    assert!(h.draft().await.proposal.is_none());
    let stale = h.draft().await.ops[0].seq;
    h.http
        .delete(format!("{}{}/{stale}", h.url, draft_routes::DRAFT_OPS))
        .send()
        .await
        .unwrap();

    // An empty draft.
    let (status, text) = propose().await;
    assert_eq!(status, 409, "{text}");
    assert!(text.contains("nothing to propose"), "{text}");
    assert_eq!(
        h.write_calls(),
        Vec::<&str>::new(),
        "nothing was written by any refusal"
    );

    // A map file with a key the model does not know: a rewrite would drop it.
    h.github.with(|g| {
        g.files.insert(
            ("m0x6A/rubato".into(), MAP_PATH.into(), "main".into()),
            format!("{original}\nteam: payments\n"),
        );
    });
    map::reload(&h.app).await.unwrap();
    h.draft_op(
        "m0x6A",
        "add_node",
        serde_json::json!({ "node": draft_node("billing") }),
    )
    .await;
    let (status, text) = propose().await;
    assert_eq!(status, 409, "{text}");
    assert!(
        text.contains("keys Rubato does not know") && text.contains("team"),
        "{text}"
    );
    assert!(h.draft().await.proposal.is_none());
    h.github.with(|g| {
        g.files.insert(
            ("m0x6A/rubato".into(), MAP_PATH.into(), "main".into()),
            original.clone(),
        );
    });
    map::reload(&h.app).await.unwrap();

    // An unrelated commit on the map branch does not refuse: the proposal starts at the new head.
    h.github.with(|g| {
        g.branches.insert(
            "m0x6A/rubato".into(),
            vec![("main".into(), "mapsha2".into())],
        );
        g.fail_write = Some(("create_ref", "boom".into()));
    });
    // ...and a failing GitHub step answers 502 naming the step, frozen in opening.
    let (status, text) = propose().await;
    assert_eq!(status, 502, "{text}");
    assert!(text.contains("step ref"), "{text}");
    assert_eq!(h.proposal_state().await, Some(ProposalState::Opening));
    assert!(h.call_args("create_ref")[0].ends_with("mapsha2"));

    // While frozen in opening the map file changes: Propose again refuses and it stays frozen;
    // Withdraw is the way out, and the draft is editable again with its operation kept.
    h.github.with(|g| {
        g.fail_write = None;
        g.files.insert(
            ("m0x6A/rubato".into(), MAP_PATH.into(), "main".into()),
            format!("{original}\n# changed again\n"),
        );
    });
    let (status, text) = propose().await;
    assert_eq!(status, 409, "{text}");
    assert_eq!(h.proposal_state().await, Some(ProposalState::Opening));
    let (status, text) = h.draft_post(draft_routes::DRAFT_WITHDRAW).await;
    assert_eq!(status, 200, "{text}");
    let after = h.draft().await;
    assert!(after.proposal.is_none());
    assert_eq!(after.ops.len(), 1);

    // A server that reads the map from a local file has no repository to propose to.
    let file = repo_root().join(MAP_PATH);
    let local = harness_with(|cfg| cfg.map_file = Some(file)).await;
    local.drafted().await;
    let (status, text) = local.draft_post(draft_routes::DRAFT_PROPOSE).await;
    assert_eq!(status, 409, "{text}");
    assert!(
        text.contains("local file") && text.contains("Copy YAML"),
        "{text}"
    );
    assert!(local.draft().await.proposal.is_none());
    println!("checked 8 refused proposals");
}

#[tokio::test]
async fn merged_proposal_clears_only_after_a_load_that_follows_the_merge() {
    use rubato_protocol::ProposalState;
    let h = harness().await;
    h.drafted().await;
    assert_eq!(h.draft_post(draft_routes::DRAFT_PROPOSE).await.0, 200);
    let p = h.draft().await.proposal.unwrap();

    // While proposed: an unrelated commit lands and the map is loaded again. The draft stays.
    h.github.with(|g| {
        let b = g.branches.get_mut("m0x6A/rubato").unwrap();
        b.iter_mut().find(|(n, _)| n == "main").unwrap().1 = "mapsha2".into();
    });
    map::reload(&h.app).await.unwrap();
    tasks::poll_once(&h.app).await.unwrap();
    assert_eq!(h.proposal_state().await, Some(ProposalState::Proposed));
    assert_eq!(h.draft().await.ops.len(), 2);

    // The pull request is merged, but the map cannot be loaded (the branch read fails): the
    // draft shows merged and keeps its operations, because no load has followed the merge.
    let merged_file = h
        .github
        .file("m0x6A/rubato", MAP_PATH, &p.branch)
        .await
        .unwrap()
        .unwrap();
    h.github.with(|g| {
        g.pulls
            .get_mut(&("m0x6A/rubato".to_owned(), p.branch.clone()))
            .unwrap()
            .merged_at = Some(chrono::Utc::now());
        g.pulls
            .get_mut(&("m0x6A/rubato".to_owned(), p.branch.clone()))
            .unwrap()
            .open = false;
        g.branches
            .get_mut("m0x6A/rubato")
            .unwrap()
            .retain(|(n, _)| n != "main");
    });
    tasks::poll_once(&h.app).await.unwrap();
    let draft = h.draft().await;
    assert_eq!(
        draft.proposal.as_ref().map(|p| p.state),
        Some(ProposalState::Merged)
    );
    assert_eq!(
        draft.ops.len(),
        2,
        "not cleared before a load that follows the merge"
    );
    assert_eq!(
        h.draft_post(draft_routes::DRAFT_WITHDRAW).await.0,
        409,
        "a merged proposal cannot be withdrawn"
    );

    // The map branch is readable again with the merged file: the next tick loads it and the
    // draft empties. The new part is now a part of the map.
    h.github.with(|g| {
        g.branches
            .get_mut("m0x6A/rubato")
            .unwrap()
            .push(("main".into(), "merged1".into()));
        g.files.insert(
            ("m0x6A/rubato".into(), MAP_PATH.into(), "main".into()),
            merged_file,
        );
    });
    tasks::poll_once(&h.app).await.unwrap();
    let ov = h.overview("m0x6A").await;
    assert!(ov.draft.ops.is_empty() && ov.draft.proposal.is_none() && ov.draft.preview.is_none());
    assert!(ov.map.map.node("billing").is_some());
    assert_eq!(ov.map.version, "merged1");
    assert!(
        h.write_calls().contains(&"delete_ref"),
        "the merged branch is deleted"
    );
    // And the draft takes operations again.
    let (status, _) = h
        .draft_op(
            "m0x6A",
            "add_node",
            serde_json::json!({ "node": draft_node("ledger") }),
        )
        .await;
    assert_eq!(status, 201);
}

#[tokio::test]
async fn closed_proposal_reopens_the_draft() {
    let h = harness().await;
    h.drafted().await;
    assert_eq!(h.draft_post(draft_routes::DRAFT_PROPOSE).await.0, 200);
    let p = h.draft().await.proposal.unwrap();
    // Someone closes the pull request on GitHub without merging.
    h.github.with(|g| {
        g.pulls
            .get_mut(&("m0x6A/rubato".to_owned(), p.branch.clone()))
            .unwrap()
            .open = false;
    });
    tasks::poll_once(&h.app).await.unwrap();
    let draft = h.draft().await;
    assert!(draft.proposal.is_none());
    assert_eq!(draft.ops.len(), 2, "every operation is kept");
    let (status, _) = h
        .draft_op(
            "alice",
            "add_node",
            serde_json::json!({ "node": draft_node("ledger") }),
        )
        .await;
    assert_eq!(status, 201, "editable again");
    assert!(h.write_calls().contains(&"delete_ref"));
}

#[tokio::test]
async fn a_pr_created_during_a_timed_out_call_is_found_from_opening() {
    use rubato_protocol::ProposalState;
    let h = harness().await;
    h.drafted().await;
    // GitHub creates the pull request, but the answer never arrives.
    h.github.with(|g| g.pull_times_out = true);
    let (status, text) = h.draft_post(draft_routes::DRAFT_PROPOSE).await;
    assert_eq!(status, 502, "{text}");
    assert!(
        text.contains("step pull") && text.contains("timed out"),
        "{text}"
    );
    let draft = h.draft().await;
    assert_eq!(
        draft.proposal.as_ref().map(|p| p.state),
        Some(ProposalState::Opening)
    );
    assert_eq!(draft.proposal.unwrap().pr_number, None);

    // The next poll tick finds it by its branch: proposed, with its number.
    tasks::poll_once(&h.app).await.unwrap();
    let p = h.draft().await.proposal.unwrap();
    assert_eq!(p.state, ProposalState::Proposed);
    assert_eq!(p.pr_number, Some(101));
    assert_eq!(
        h.call_args("create_pull").len(),
        1,
        "one pull request, not two"
    );
    // The proposal's lookup comes after the per-issue reads and before the rate-limit read,
    // which stays the last call of a tick.
    let tick = names(&h.github.calls());
    let lookup = tick.iter().rposition(|n| *n == "pull_for_branch").unwrap();
    assert_eq!(tick.last(), Some(&"rate_limit"));
    assert!(lookup < tick.len() - 1);

    // The same on Propose again without waiting for the tick.
    let other = harness().await;
    other.drafted().await;
    other.github.with(|g| g.pull_times_out = true);
    assert_eq!(other.draft_post(draft_routes::DRAFT_PROPOSE).await.0, 502);
    assert_eq!(other.draft_post(draft_routes::DRAFT_PROPOSE).await.0, 200);
    assert_eq!(other.call_args("create_pull").len(), 1);
    assert_eq!(other.proposal_state().await, Some(ProposalState::Proposed));
}

#[tokio::test]
async fn withdraw_closes_the_pr_and_reopens_the_draft() {
    let h = harness().await;
    h.drafted().await;
    // Nothing to withdraw yet.
    assert_eq!(h.draft_post(draft_routes::DRAFT_WITHDRAW).await.0, 409);
    assert_eq!(h.draft_post(draft_routes::DRAFT_PROPOSE).await.0, 200);
    let p = h.draft().await.proposal.unwrap();

    // GitHub will not close it: 502, and the proposal stays.
    h.github
        .with(|g| g.fail_write = Some(("close_pull", "boom".into())));
    let (status, text) = h.draft_post(draft_routes::DRAFT_WITHDRAW).await;
    assert_eq!(status, 502, "{text}");
    assert!(text.contains("step close"), "{text}");
    assert!(h.draft().await.proposal.is_some());

    h.github.with(|g| g.fail_write = None);
    let (status, text) = h.draft_post(draft_routes::DRAFT_WITHDRAW).await;
    assert_eq!(status, 200, "{text}");
    assert_eq!(
        h.call_args("close_pull").last().map(String::as_str),
        Some("m0x6A/rubato 101")
    );
    assert_eq!(
        h.call_args("delete_ref"),
        [format!("m0x6A/rubato {}", p.branch)]
    );
    let draft = h.draft().await;
    assert!(draft.proposal.is_none());
    assert_eq!(draft.ops.len(), 2, "every operation is kept");
    let (status, _) = h
        .draft_op(
            "alice",
            "add_node",
            serde_json::json!({ "node": draft_node("ledger") }),
        )
        .await;
    assert_eq!(status, 201, "editable again");
}

// ----- issue #49: fewer GitHub calls per tracked issue ---------------------------------------

const PLAN_49: &str = "---\nissue: m0x6A/rubato#1\n---\n## Affected parts\n| Node | Status | What changes | Seams |\n| --- | --- | --- | --- |\n| rubato-server | affected | x | server-github |\n## O-rows\n| Seam | Breaks like | Signal | Panel | Owner |\n| --- | --- | --- | --- | --- |\n| server-github | y | z | p | rubato-server |\n";

fn open_pull(number: u64, sha: &str) -> PullInfo {
    PullInfo {
        number,
        open: true,
        draft: false,
        head_sha: sha.into(),
        merged_at: None,
        updated_at: chrono::Utc::now(),
        url: format!("pr{number}"),
        base: None,
        title: String::new(),
        author: String::new(),
    }
}

impl Harness {
    async fn pin_issue(&self, n: u64) {
        let r = self
            .http
            .post(format!("{}{}", self.url, pin_routes::PINS))
            .json(&PinRequest {
                issue: IssueRef::new("m0x6A/rubato", n),
                target: MapRef::node("rubato-server"),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 201);
    }

    /// Issue `n` open, with branch `issue/<n>-x` at `s<n>`, a plan on it, and optionally an open
    /// green pull request.
    fn working_issue(&self, n: u64, with_pr: bool) {
        self.github.with(|g| {
            let branch = format!("issue/{n}-x");
            let sha = format!("s{n}");
            g.branches
                .get_mut("m0x6A/rubato")
                .unwrap()
                .push((branch.clone(), sha.clone()));
            g.files.insert(
                (
                    "m0x6A/rubato".into(),
                    format!("docs/plans/{n}.md"),
                    branch.clone(),
                ),
                PLAN_49.replace("#1", &format!("#{n}")),
            );
            if with_pr {
                g.pulls
                    .insert(("m0x6A/rubato".into(), branch), open_pull(1000 + n, &sha));
                g.checks.insert(sha, ChecksStatus::Green);
            }
            g.open
                .entry("m0x6A/rubato".into())
                .or_default()
                .push(open_issue(n, &format!("issue {n}")));
        });
    }

    async fn state_of(&self, n: u64) -> ProgressState {
        let ov = self.overview("m0x6A").await;
        ov.issues
            .iter()
            .find(|i| i.issue.number == n)
            .unwrap()
            .progress
            .state
    }
}

/// AC2: 30 tracked issues at the default tick for one hour stay above 10% of the budget.
#[tokio::test]
async fn thirty_tracked_issues_stay_inside_the_rate_limit_budget() {
    let h = harness().await;
    for n in 1..=30 {
        h.working_issue(n, true);
        h.pin_issue(n).await;
    }
    let budget = 5000;
    h.github.with(|g| {
        g.calls.clear();
        g.budget = Some(budget);
    });
    let secs = rubato_protocol::Limits::default().github_poll_interval_secs;
    let ticks = 3600 / secs;
    let mut poller = tasks::Poller::default();
    let mut clock = tasks::LaneClock::new(secs);
    let mut full = 0;
    for _ in 0..ticks {
        let lane = clock.next_lane();
        if lane == tasks::Lane::Full {
            full += 1;
        }
        poller.tick(&h.app, lane).await.unwrap();
    }
    let spent = h.github.calls().len() as u64;
    let (remaining, limit) = h.github.rate_limit().await.unwrap();
    println!(
        "checked {ticks} ticks ({full} full) over 30 issues: {spent} GitHub calls, {remaining} of {limit} left"
    );
    assert_eq!(full, 12, "a full tick every 300 s");
    assert!(
        remaining * 10 > limit,
        "rate limit under 10% after an hour: {spent} calls"
    );
    assert_eq!(h.state_of(7).await, ProgressState::InReview);
}

/// S5, N2: a merge is seen on the next tick, even a fast one.
#[tokio::test]
async fn a_pull_request_that_leaves_the_open_listing_is_read_at_once() {
    let h = harness().await;
    h.working_issue(5, true);
    h.pin_issue(5).await;
    let mut poller = tasks::Poller::default();
    poller.tick(&h.app, tasks::Lane::Full).await.unwrap();
    assert_eq!(h.state_of(5).await, ProgressState::InReview);
    h.github.with(|g| {
        let pr = g
            .pulls
            .get_mut(&("m0x6A/rubato".to_string(), "issue/5-x".to_string()))
            .unwrap();
        pr.open = false;
        pr.merged_at = Some(chrono::Utc::now());
        g.calls.clear();
    });
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    assert_eq!(h.call_args("pull_for_branch"), ["m0x6A/rubato issue/5-x"]);
    assert!(h.call_args("checks").is_empty(), "no checks once merged");
    assert_eq!(h.state_of(5).await, ProgressState::Done);
    // Final now: no more look-ups, on either lane.
    h.github.with(|g| g.calls.clear());
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    poller.tick(&h.app, tasks::Lane::Full).await.unwrap();
    assert!(h.call_args("pull_for_branch").is_empty());
    println!("checked {} calls after the merge", h.github.calls().len());
}

/// S6: a closed issue gets one last pass, then no calls of its own until it reopens.
#[tokio::test]
async fn a_closed_issue_is_settled_until_it_reopens() {
    let h = harness().await;
    h.working_issue(6, false);
    h.pin_issue(6).await;
    let mut poller = tasks::Poller::default();
    poller.tick(&h.app, tasks::Lane::Full).await.unwrap();
    // Closed on GitHub: gone from the open listing.
    h.github.with(|g| {
        g.open.get_mut("m0x6A/rubato").unwrap().clear();
        g.issues.insert(
            ("m0x6A/rubato".into(), 6),
            IssueInfo {
                title: "issue 6".into(),
                state: "closed".into(),
                url: "u6".into(),
            },
        );
        g.calls.clear();
    });
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    assert_eq!(h.call_args("issue"), ["m0x6A/rubato#6"]);
    assert_eq!(
        h.call_args("issue_comments"),
        ["m0x6A/rubato#6"],
        "the last pass reads the comments"
    );
    let calls_of_6 = |h: &Harness| {
        h.github
            .calls()
            .into_iter()
            .filter(|(_, a)| a.contains("#6") || a.contains("issue/6-"))
            .count()
    };
    h.github.with(|g| g.calls.clear());
    poller.tick(&h.app, tasks::Lane::Full).await.unwrap();
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    assert_eq!(calls_of_6(&h), 0, "settled: {:?}", h.github.calls());
    // Reopened: back in the listing, polled again.
    h.github.with(|g| {
        g.open
            .get_mut("m0x6A/rubato")
            .unwrap()
            .push(open_issue(6, "issue 6"));
        g.calls.clear();
    });
    poller.tick(&h.app, tasks::Lane::Full).await.unwrap();
    assert_eq!(h.call_args("issue_comments"), ["m0x6A/rubato#6"]);
    println!("checked a close and a reopen");
}

/// #265: GitHub is the source. An issue closed without a merge is closed and finished in the
/// overview, its progress untouched, and open again when it reopens.
#[tokio::test]
async fn a_closed_unmerged_issue_is_closed_in_the_overview_until_it_reopens() {
    let h = harness().await;
    h.working_issue(6, false);
    h.pin_issue(6).await;
    let mut poller = tasks::Poller::default();
    poller.tick(&h.app, tasks::Lane::Full).await.unwrap();
    let flags = |ov: &Overview| {
        let i = ov.issues.iter().find(|i| i.issue.number == 6).unwrap();
        (i.closed, i.finished, i.progress.state)
    };
    let (closed, finished, state_open) = flags(&h.overview("m0x6A").await);
    assert!(!closed && !finished, "open on GitHub");
    assert_ne!(state_open, ProgressState::Done);
    h.github.with(|g| {
        g.open.get_mut("m0x6A/rubato").unwrap().clear();
        g.issues.insert(
            ("m0x6A/rubato".into(), 6),
            IssueInfo {
                title: "issue 6".into(),
                state: "closed".into(),
                url: "u6".into(),
            },
        );
    });
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    assert_eq!(
        flags(&h.overview("m0x6A").await),
        (true, true, state_open),
        "closed and finished; progress is not touched"
    );
    h.github.with(|g| {
        g.open
            .get_mut("m0x6A/rubato")
            .unwrap()
            .push(open_issue(6, "issue 6"));
    });
    poller.tick(&h.app, tasks::Lane::Full).await.unwrap();
    assert_eq!(
        flags(&h.overview("m0x6A").await),
        (false, false, state_open),
        "reopened"
    );
    println!("checked a close and a reopen in the overview");
}

/// #384, ADR 0092 with ADR 0023: a close made from Rubato goes through the poll, not around it.
/// The route writes nothing the overview reads; the next tick sees the close itself, gives the
/// issue its one last full pass (its comments, once) and then makes no call for it.
#[tokio::test]
async fn an_issue_closed_from_rubato_still_gets_its_last_full_pass() {
    let h = merging_harness().await;
    h.working_issue(6, false);
    h.pin_issue(6).await;
    let seen = chrono::Utc::now();
    h.github.with(|g| {
        g.details.insert(
            ("m0x6A/rubato".into(), 6),
            rubato_server::kernel::github::IssueFull {
                title: "issue 6".into(),
                body: String::new(),
                state: "open".into(),
                state_reason: None,
                labels: vec![],
                author: "ada".into(),
                url: "u6".into(),
                updated_at: seen,
            },
        );
    });
    let mut poller = tasks::Poller::default();
    poller.tick(&h.app, tasks::Lane::Full).await.unwrap();
    h.github.with(|g| g.calls.clear());
    let closed = |ov: &Overview| {
        ov.issues
            .iter()
            .find(|i| i.issue.number == 6)
            .unwrap()
            .closed
    };

    let r = h
        .http
        .patch(format!("{}/api/issues/m0x6A/rubato/6", h.url))
        .header("x-rubato-dev-user", "m0x6A")
        .json(&serde_json::json!({"base_updated_at": seen, "state": "completed"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200, "{}", r.text().await.unwrap());
    assert_eq!(h.call_args("update_issue_as").len(), 1);
    assert!(
        !closed(&h.overview("m0x6A").await),
        "the route does not write the poll's state"
    );

    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    assert!(closed(&h.overview("m0x6A").await), "the tick saw the close");
    assert_eq!(
        h.call_args("issue_comments"),
        ["m0x6A/rubato#6"],
        "its last full pass"
    );

    h.github.with(|g| g.calls.clear());
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    poller.tick(&h.app, tasks::Lane::Full).await.unwrap();
    let for_six: Vec<_> = h
        .github
        .calls()
        .into_iter()
        .filter(|(k, a)| matches!(*k, "issue" | "issue_comments") && a.ends_with("#6"))
        .collect();
    assert!(for_six.is_empty(), "settled: {for_six:?}");
    println!("checked a close from Rubato over 4 ticks");
}

/// #384: an issue GitHub no longer has (deleted, or moved to another repo) is kept as closed
/// and not asked for again. Before, it stayed "open" and was read on every tick.
#[tokio::test]
async fn an_issue_github_no_longer_has_settles_as_gone() {
    let h = harness().await;
    h.working_issue(6, false);
    h.pin_issue(6).await;
    let mut poller = tasks::Poller::default();
    poller.tick(&h.app, tasks::Lane::Full).await.unwrap();
    // Gone: in no listing, and GitHub says it has no such issue.
    h.github.with(|g| {
        g.open.get_mut("m0x6A/rubato").unwrap().clear();
        g.issues.insert(
            ("m0x6A/rubato".into(), 6),
            IssueInfo {
                title: String::new(),
                state: rubato_server::kernel::github::ISSUE_GONE.into(),
                url: String::new(),
            },
        );
        g.calls.clear();
    });
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    assert_eq!(h.call_args("issue"), ["m0x6A/rubato#6"], "asked once");
    assert!(
        h.call_args("issue_comments").is_empty(),
        "no last pass: its comments cannot be read"
    );
    let ov = h.overview("m0x6A").await;
    let i = ov.issues.iter().find(|i| i.issue.number == 6).unwrap();
    assert!(i.closed && i.finished, "kept as closed");
    assert_eq!(i.title.as_deref(), Some("issue 6"), "with the title it had");

    h.github.with(|g| g.calls.clear());
    let mut ticks = 0;
    for lane in [tasks::Lane::Fast, tasks::Lane::Full, tasks::Lane::Fast] {
        poller.tick(&h.app, lane).await.unwrap();
        ticks += 1;
    }
    let for_six: Vec<_> = h
        .github
        .calls()
        .into_iter()
        .filter(|(_, a)| a.ends_with("#6"))
        .collect();
    assert!(for_six.is_empty(), "not asked for again: {for_six:?}");
    println!("checked a gone issue over {ticks} more ticks: no call for it");
}

/// S3, N3: the plan file is read again only when the branch head moves.
#[tokio::test]
async fn the_plan_file_is_read_again_only_when_the_branch_moves() {
    let h = harness().await;
    h.working_issue(8, false);
    h.pin_issue(8).await;
    h.github.with(|g| g.calls.clear());
    let mut poller = tasks::Poller::default();
    poller.tick(&h.app, tasks::Lane::Full).await.unwrap();
    assert_eq!(h.call_args("file").len(), 1);
    h.github.with(|g| g.calls.clear());
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    poller.tick(&h.app, tasks::Lane::Full).await.unwrap();
    assert!(h.call_args("file").is_empty(), "head did not move");
    h.github.with(|g| {
        let b = g.branches.get_mut("m0x6A/rubato").unwrap();
        b.iter_mut().find(|(n, _)| n == "issue/8-x").unwrap().1 = "s8b".into();
    });
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    assert_eq!(
        h.call_args("file"),
        ["m0x6A/rubato docs/plans/8.md s8b"],
        "read at the new head sha, not at the branch name (ADR 0055)"
    );
    println!("checked 4 ticks of plan reads");
}

/// S5: a merge that deletes the head branch still reaches Done on the next tick.
#[tokio::test]
async fn a_merge_that_deletes_the_branch_is_done_on_the_next_tick() {
    let h = harness().await;
    h.working_issue(11, true);
    h.pin_issue(11).await;
    let mut poller = tasks::Poller::default();
    poller.tick(&h.app, tasks::Lane::Full).await.unwrap();
    assert_eq!(h.state_of(11).await, ProgressState::InReview);
    h.github.with(|g| {
        g.branches
            .get_mut("m0x6A/rubato")
            .unwrap()
            .retain(|(n, _)| n != "issue/11-x");
        let pr = g
            .pulls
            .get_mut(&("m0x6A/rubato".to_string(), "issue/11-x".to_string()))
            .unwrap();
        pr.open = false;
        pr.merged_at = Some(chrono::Utc::now());
        g.calls.clear();
    });
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    assert_eq!(h.call_args("pull_for_branch"), ["m0x6A/rubato issue/11-x"]);
    assert_eq!(h.state_of(11).await, ProgressState::Done);
    println!("checked a merge with the branch deleted");
}

/// S6: an issue closed while its pull request is open is not settled; the merge still lands.
#[tokio::test]
async fn a_closed_issue_with_an_open_pull_request_still_reaches_done() {
    let h = harness().await;
    h.working_issue(12, true);
    h.pin_issue(12).await;
    let mut poller = tasks::Poller::default();
    poller.tick(&h.app, tasks::Lane::Full).await.unwrap();
    h.github.with(|g| {
        g.open.get_mut("m0x6A/rubato").unwrap().clear();
        g.issues.insert(
            ("m0x6A/rubato".into(), 12),
            IssueInfo {
                title: "issue 12".into(),
                state: "closed".into(),
                url: "u12".into(),
            },
        );
    });
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    h.github.with(|g| {
        let pr = g
            .pulls
            .get_mut(&("m0x6A/rubato".to_string(), "issue/12-x".to_string()))
            .unwrap();
        pr.open = false;
        pr.merged_at = Some(chrono::Utc::now());
    });
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    assert_eq!(h.state_of(12).await, ProgressState::Done);
    println!("checked a close before the merge");
}

/// §9.1: a last pass that fails is retried on the next tick, not lost to the settled rule.
#[tokio::test]
async fn a_failed_last_pass_is_retried() {
    let h = harness().await;
    h.working_issue(13, false);
    h.pin_issue(13).await;
    let mut poller = tasks::Poller::default();
    poller.tick(&h.app, tasks::Lane::Full).await.unwrap();
    h.github.with(|g| {
        g.open.get_mut("m0x6A/rubato").unwrap().clear();
        g.issues.insert(
            ("m0x6A/rubato".into(), 13),
            IssueInfo {
                title: "issue 13".into(),
                state: "closed".into(),
                url: "u13".into(),
            },
        );
        g.comments_error = Some("boom".into());
    });
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    h.github.with(|g| {
        g.comments_error = None;
        g.calls.clear();
    });
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    assert_eq!(
        h.call_args("issue_comments"),
        ["m0x6A/rubato#13"],
        "retried"
    );
    h.github.with(|g| g.calls.clear());
    poller.tick(&h.app, tasks::Lane::Full).await.unwrap();
    assert!(h.call_args("issue_comments").is_empty(), "settled after it");
    println!("checked a failed last pass");
}

/// N5: a failed open-pull-request listing falls back to one look-up per issue.
#[tokio::test]
async fn poll_falls_back_when_the_pull_listing_fails() {
    let h = harness().await;
    h.working_issue(9, true);
    h.pin_issue(9).await;
    h.github.with(|g| {
        g.open_pulls_error = Some("boom".into());
        g.calls.clear();
    });
    let mut poller = tasks::Poller::default();
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    assert_eq!(h.call_args("open_pulls").len(), 1, "once per repo");
    assert_eq!(h.call_args("pull_for_branch"), ["m0x6A/rubato issue/9-x"]);
    assert_eq!(h.state_of(9).await, ProgressState::InReview);
    println!("checked the fallback");
}

// ----- issue #71, PR 4: issues created from Rubato (ADR 0025) --------------------------------

fn new_issue(request_id: &str, target: MapRef) -> rubato_protocol::NewIssueRequest {
    rubato_protocol::NewIssueRequest {
        request_id: request_id.into(),
        repo: "m0x6A/rubato".into(),
        target,
        title: "Poll less".into(),
        summary: "The poll costs too many calls.".into(),
        does: vec!["Lists branches once per repo.".into()],
        know: vec!["The call-order test asserts fewer calls.".into()],
        must_not_break: vec!["Progress latency.".into()],
        context: None,
        open_questions: vec![],
    }
}

impl Harness {
    async fn create_issue(
        &self,
        req: &rubato_protocol::NewIssueRequest,
    ) -> (u16, rubato_protocol::NewIssueResponse) {
        let r = self
            .http
            .post(format!(
                "{}{}",
                self.url,
                rubato_protocol::issue_new::routes::ISSUES
            ))
            .json(req)
            .send()
            .await
            .unwrap();
        let status = r.status().as_u16();
        let text = r.text().await.unwrap();
        let body = serde_json::from_str(&text).unwrap_or(rubato_protocol::NewIssueResponse {
            state: rubato_protocol::CreationState::Failed,
            issue: None,
            url: None,
            message: Some(text),
        });
        (status, body)
    }

    fn creates(&self) -> usize {
        self.call_args("create_issue").len()
    }

    fn can_create(&self, yes: bool) {
        self.github.with(|g| {
            g.writes = true;
            g.issues_write = yes;
        });
    }
}

#[tokio::test]
async fn an_issue_created_from_a_part_is_pinned_there_once() {
    use rubato_protocol::CreationState;
    let h = harness().await;
    h.can_create(true);
    let ov = h.overview("m0x6A").await;
    assert!(ov.can_create_issues);
    let req = new_issue("r-1", MapRef::node("rubato-server"));
    let (status, r) = h.create_issue(&req).await;
    assert_eq!(status, 201, "{r:?}");
    assert_eq!(r.state, CreationState::Created);
    let issue = r.issue.clone().unwrap();
    // The body GitHub got: the pattern, the creator in backticks, the two lines.
    let body = h.github.inner.lock().unwrap().open["m0x6A/rubato"]
        .iter()
        .find(|i| i.number == issue.number)
        .unwrap()
        .body
        .clone();
    assert!(body.starts_with("## Summary\n"), "{body}");
    assert!(body.contains("Opened in Rubato by `m0x6A`."), "{body}");
    assert!(
        body.ends_with("Rubato-Request: r-1\nMap: node rubato-server\n"),
        "{body}"
    );
    let ov = h.overview("m0x6A").await;
    let s = ov
        .issues
        .iter()
        .find(|i| i.issue == issue)
        .expect("tracked");
    assert_eq!(s.progress.state, ProgressState::Planned);

    // The same request again: the same answer, no second issue.
    let (status, again) = h.create_issue(&req).await;
    assert_eq!(status, 200);
    assert_eq!(again.issue, Some(issue.clone()));
    assert_eq!(h.creates(), 1, "one POST for one request id");

    // A person unpins it; the next tick does not pin it again from its Map: line.
    let r = h
        .http
        .delete(format!("{}{}", h.url, pin_routes::PINS))
        .json(&PinRequest {
            issue: issue.clone(),
            target: MapRef::node("rubato-server"),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    tasks::poll_once(&h.app).await.unwrap();
    let ov = h.overview("m0x6A").await;
    assert!(
        ov.issues.iter().all(|i| i.issue != issue),
        "the unpin sticks"
    );
}

/// The gate: without Issues: write nothing is sent. Remove the `can_create_issues` check in the
/// handler and this fails on the `create_issue` call count.
#[tokio::test]
async fn creation_is_refused_without_the_permission_and_for_unknown_targets() {
    let h = harness().await;
    let (status, r) = h
        .create_issue(&new_issue("r-1", MapRef::node("rubato-server")))
        .await;
    assert_eq!(status, 409, "a port that cannot write: {r:?}");
    h.can_create(false);
    let (status, r) = h
        .create_issue(&new_issue("r-2", MapRef::node("rubato-server")))
        .await;
    assert_eq!(status, 409, "{r:?}");
    assert!(r.message.unwrap().contains("Issues: write"));
    assert!(!h.overview("m0x6A").await.can_create_issues);
    h.can_create(true);
    let (status, _) = h
        .create_issue(&new_issue("r-3", MapRef::node("billing")))
        .await;
    assert_eq!(status, 422);
    let (status, _) = h
        .create_issue(&new_issue("r-4", MapRef::seam("rubato-server")))
        .await;
    assert_eq!(status, 422, "a node id as a seam");
    let mut no_know = new_issue("r-5", MapRef::node("web"));
    no_know.know.clear();
    let (status, r) = h.create_issue(&no_know).await;
    assert_eq!(status, 422);
    assert!(r.message.unwrap().contains("How we'll know it works"));
    assert_eq!(h.creates(), 0, "nothing was sent");
    println!("checked 6 refusals");
}

#[tokio::test]
async fn a_403_fails_the_request_and_clears_the_capability() {
    use rubato_protocol::CreationState;
    let h = harness().await;
    h.can_create(true);
    h.github.with(|g| {
        g.fail_write = Some((
            "create_issue",
            "403 Resource not accessible by integration".into(),
        ))
    });
    let (status, r) = h.create_issue(&new_issue("r-1", MapRef::node("web"))).await;
    assert_eq!(status, 502, "{r:?}");
    assert_eq!(r.state, CreationState::Failed);
    assert!(!h.overview("m0x6A").await.can_create_issues);
    let (status, _) = h.create_issue(&new_issue("r-2", MapRef::node("web"))).await;
    assert_eq!(status, 409, "refused until the next permission read");
    assert_eq!(h.creates(), 1);
}

/// A create that does not answer: the row stays opening, a resubmit sends nothing, and the next
/// listing finds the issue by its `Rubato-Request:` line and pins it.
#[tokio::test]
async fn a_create_that_timed_out_is_found_by_its_request_line() {
    use rubato_protocol::CreationState;
    let h = harness().await;
    h.can_create(true);
    h.github.with(|g| g.issue_times_out = true);
    let req = new_issue("r-1", MapRef::seam("web-server"));
    let (status, r) = h.create_issue(&req).await;
    assert_eq!(status, 202, "{r:?}");
    assert_eq!(r.state, CreationState::Opening);
    assert!(r.message.unwrap().contains("may exist"));
    let (status, r) = h.create_issue(&req).await;
    assert_eq!(status, 202);
    assert!(r.message.unwrap().starts_with("Still opening"));
    assert_eq!(h.creates(), 1, "a resubmit while opening sends nothing");

    tasks::poll_once(&h.app).await.unwrap();
    let (status, r) = h.create_issue(&req).await;
    assert_eq!(status, 200);
    assert_eq!(r.state, CreationState::Created);
    let issue = r.issue.unwrap();
    let ov = h.overview("m0x6A").await;
    assert!(
        ov.issues.iter().any(|i| i.issue == issue),
        "found and pinned"
    );
    assert_eq!(h.creates(), 1);
}

/// Issue #165: only the App's own issue finishes a create that timed out. Two later issues copy
/// its `Rubato-Request:` line, one from a stranger and one from another Bot, both numbered above
/// the App's; neither is pinned, with the App's login known or not yet read.
#[tokio::test]
async fn a_request_line_counts_only_on_the_apps_issue() {
    use rubato_protocol::CreationState;
    for app_login in [Some("rubato[bot]"), None] {
        let h = harness().await;
        h.can_create(true);
        h.github.with(|g| {
            g.issue_times_out = true;
            g.app_login = app_login.map(str::to_owned);
        });
        let req = new_issue("r-1", MapRef::seam("web-server"));
        let (status, _) = h.create_issue(&req).await;
        assert_eq!(status, 202);
        let apps = h.github.inner.lock().unwrap().open["m0x6A/rubato"][0].clone();
        assert!(apps.author_is_bot && apps.body.contains("Rubato-Request: r-1"));
        h.github.with(|g| {
            let copy = |n: u64, author: &str, bot: bool, association: &str| {
                rubato_server::kernel::github::OpenIssueInfo {
                    number: n,
                    url: format!("https://github.com/m0x6A/rubato/issues/{n}"),
                    author: author.into(),
                    author_is_bot: bot,
                    author_association: association.into(),
                    ..apps.clone()
                }
            };
            let open = g.open.get_mut("m0x6A/rubato").unwrap();
            open.push(copy(apps.number + 1, "stranger", false, "NONE"));
            if app_login.is_some() {
                open.push(copy(apps.number + 2, "other-app[bot]", true, "NONE"));
            }
        });

        tasks::poll_once(&h.app).await.unwrap();
        let (status, r) = h.create_issue(&req).await;
        assert_eq!(
            (status, r.state),
            (200, CreationState::Created),
            "{app_login:?}"
        );
        assert_eq!(
            r.issue.as_ref().map(|i| i.number),
            Some(apps.number),
            "{app_login:?}: the App's issue, not a copy"
        );
        let ov = h.overview("m0x6A").await;
        let pinned: Vec<u64> = ov
            .issues
            .iter()
            .filter(|i| i.issue.repo == "m0x6A/rubato")
            .map(|i| i.issue.number)
            .filter(|n| *n >= apps.number)
            .collect();
        assert_eq!(pinned, [apps.number], "{app_login:?}");
    }
}

#[tokio::test]
async fn a_create_unseen_for_ten_minutes_fails() {
    use rubato_protocol::CreationState;
    let h = harness().await;
    h.can_create(true);
    // GitHub answers with an error and creates nothing.
    h.github
        .with(|g| g.fail_write = Some(("create_issue", "connection reset".into())));
    let req = new_issue("r-1", MapRef::node("web"));
    let (status, r) = h.create_issue(&req).await;
    assert_eq!((status, r.state), (202, CreationState::Opening));
    // Within ten minutes the listing does not give up on it.
    tasks::poll_once(&h.app).await.unwrap();
    assert_eq!(h.create_issue(&req).await.1.state, CreationState::Opening);
    sqlx::query("UPDATE issue_creations SET created_at = '2026-01-01T00:00:00+00:00'")
        .execute(&h.app.db)
        .await
        .unwrap();
    tasks::poll_once(&h.app).await.unwrap();
    let (status, r) = h.create_issue(&req).await;
    assert_eq!((status, r.state), (409, CreationState::Failed));
    assert_eq!(h.creates(), 1);
}

// ---- Issue #80: plans discovered by branch, the fit gate, the plan branch of a stack ----

/// ADR 0032: an open issue nobody pinned, launched or worked on, with a plan on its `issue/`
/// branch, is found and tracked; the discovery tick reads only the plan file for it, and the
/// issue stays in Not pinned.
#[tokio::test]
async fn an_untracked_plan_branch_is_discovered_and_stays_not_pinned() {
    let h = harness().await;
    h.working_issue(90, false);
    h.github.with(|g| g.calls.clear());
    let mut poller = tasks::Poller::default();
    poller.tick(&h.app, tasks::Lane::Full).await.unwrap();
    let for_90: Vec<_> = h
        .github
        .calls()
        .into_iter()
        .filter(|(_, args)| args.contains("#90") || args.contains("90.md"))
        .collect();
    assert_eq!(
        for_90,
        [("file", "m0x6A/rubato docs/plans/90.md s90".to_owned())],
        "discovery reads the plan file and nothing else for an untracked issue"
    );

    let ov = h.overview("m0x6A").await;
    let one = ov
        .issues
        .iter()
        .find(|i| i.issue.number == 90)
        .expect("a discovered plan makes the issue tracked");
    assert!(one.plan.is_some());
    assert!(one.fit.as_ref().is_some_and(|f| f.fits), "{:?}", one.fit);
    assert!(
        ov.backlog.issues.iter().any(|i| i.issue.number == 90),
        "tracked only by its plan, it is still not pinned"
    );
    let repo = ov
        .repos
        .iter()
        .find(|r| r.repo == "m0x6A/rubato")
        .expect("the map's repo");
    assert!(
        repo.in_map && repo.plans >= 1 && repo.open_issues >= 1,
        "{repo:?}"
    );

    // From the next tick on it is an ordinary tracked issue.
    h.github.with(|g| g.calls.clear());
    poller.tick(&h.app, tasks::Lane::Full).await.unwrap();
    assert!(
        h.github
            .calls()
            .iter()
            .any(|(k, a)| *k == "issue_comments" && a == "m0x6A/rubato#90")
    );
}

/// ADR 0032's budget, in numbers: `issue/` refs are paged by 100 (the fake counts pages), an
/// unchanged head is not read again, and a branch without a plan file costs one read per head.
#[tokio::test]
async fn discovery_stays_inside_its_budget() {
    let h = harness().await;
    h.github.with(|g| {
        let b = g.branches.get_mut("m0x6A/rubato").unwrap();
        for n in 1000..1250 {
            b.push((format!("issue/{n}-old"), format!("o{n}")));
        }
        b.push(("issue/91-x".into(), "s91".into()));
        g.open
            .entry("m0x6A/rubato".into())
            .or_default()
            .push(open_issue(91, "no plan yet"));
    });
    let mut refs = 0;
    h.github.with(|g| refs = g.branches["m0x6A/rubato"].len());
    let pages = refs.div_ceil(100);
    assert!(pages >= 3, "{refs} refs");
    let mut poller = tasks::Poller::default();
    let mut checked = 0;
    for tick in 0..3 {
        h.github.with(|g| g.calls.clear());
        poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
        let calls = h.github.calls();
        let listings = calls.iter().filter(|(k, _)| *k == "branches").count();
        assert_eq!(listings, pages, "tick {tick}: one listing, {pages} pages");
        let reads_91 = calls
            .iter()
            .filter(|(k, a)| *k == "file" && a.contains("91.md"))
            .count();
        assert_eq!(
            reads_91,
            usize::from(tick == 0),
            "tick {tick}: one read per head"
        );
        assert!(
            !calls.iter().any(|(k, a)| a.contains("#91") && *k != "file"),
            "tick {tick}: no pull request, comment or checks call for an untracked issue"
        );
        checked += listings + reads_91;
    }
    // A new head is read once more.
    h.github.with(|g| {
        let b = g.branches.get_mut("m0x6A/rubato").unwrap();
        b.iter_mut().find(|(n, _)| n == "issue/91-x").unwrap().1 = "s91b".into();
        g.calls.clear();
    });
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    assert_eq!(
        h.github
            .calls()
            .iter()
            .filter(|(k, a)| *k == "file" && a.contains("91.md"))
            .count(),
        1
    );
    println!("checked {checked} calls over 3 ticks against the ADR 0032 budget");
}

/// ADR 0032: in a stack of `issue/92-*` branches the plan is read from the bottom one, whose
/// pull request merges into a branch outside `issue/`; an approval that names a branch wins.
#[tokio::test]
async fn a_stack_reads_the_plan_from_the_bottom_then_from_the_approved_branch() {
    let h = harness().await;
    let plan = |title: &str| {
        PLAN_49.replace("#1", "#92").replace(
            "---\n## Affected",
            &format!("title: {title}\n---\n## Affected"),
        )
    };
    h.github.with(|g| {
        let b = g.branches.get_mut("m0x6A/rubato").unwrap();
        b.push(("issue/92-a-top".into(), "top".into()));
        b.push(("issue/92-z-bottom".into(), "bottom".into()));
        for (branch, title) in [("issue/92-a-top", "top"), ("issue/92-z-bottom", "bottom")] {
            g.files.insert(
                (
                    "m0x6A/rubato".into(),
                    "docs/plans/92.md".into(),
                    branch.into(),
                ),
                plan(title),
            );
        }
        let mut top = open_pull(1, "top");
        top.base = Some("issue/92-z-bottom".into());
        let mut bottom = open_pull(2, "bottom");
        bottom.base = Some("main".into());
        g.pulls
            .insert(("m0x6A/rubato".into(), "issue/92-a-top".into()), top);
        g.pulls
            .insert(("m0x6A/rubato".into(), "issue/92-z-bottom".into()), bottom);
    });
    h.pin_issue(92).await;
    tasks::poll_once(&h.app).await.unwrap();
    let read_from = |ov: &Overview| {
        ov.issues
            .iter()
            .find(|i| i.issue.number == 92)
            .and_then(|i| i.plan.as_ref())
            .and_then(|p| p.git_ref.clone())
    };
    assert_eq!(
        read_from(&h.overview("m0x6A").await).as_deref(),
        Some("issue/92-z-bottom"),
        "first by name would be the top of the stack"
    );

    h.github.with(|g| {
        g.comments.insert(
            ("m0x6A/rubato".into(), 92),
            vec![comment(
                1,
                "m0x6A",
                "OWNER",
                false,
                "Approved: plan 0123456789 on issue/92-a-top",
            )],
        );
    });
    let mut poller = tasks::Poller::default();
    poller.tick(&h.app, tasks::Lane::Full).await.unwrap(); // reads the comment
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap(); // reads the plan there
    assert_eq!(
        read_from(&h.overview("m0x6A").await).as_deref(),
        Some("issue/92-a-top")
    );
}

/// ADR 0054: the poll's `BranchPrefs` come from the merged list `tasks.rs` builds, and prefer
/// the branch of the newest Rubato approval: over the bottom of the stack, and over a newer
/// counted comment naming the bottom. Without the approval both of those say the bottom.
#[tokio::test]
async fn the_poll_reads_the_plan_from_the_branch_approved_in_rubato() {
    // The cutover is set (approval in Rubato on) and an hour away (comments still count).
    let h = harness_with(|c| {
        c.comment_approvals_until = Some(chrono::Utc::now() + chrono::Duration::hours(1));
    })
    .await;
    let plan = |title: &str| {
        PLAN_49.replace("#1", "#93").replace(
            "---\n## Affected",
            &format!("title: {title}\n---\n## Affected"),
        )
    };
    let (top, bottom) = ("issue/93-a-top", "issue/93-z-bottom");
    h.github.with(|g| {
        let b = g.branches.get_mut("m0x6A/rubato").unwrap();
        b.push((top.into(), "top".into()));
        b.push((bottom.into(), "bottom".into()));
        for (branch, title) in [(top, "top"), (bottom, "bottom")] {
            g.files.insert(
                (
                    "m0x6A/rubato".into(),
                    "docs/plans/93.md".into(),
                    branch.into(),
                ),
                plan(title),
            );
        }
        let mut t = open_pull(1, "top");
        t.base = Some(bottom.into());
        let mut b = open_pull(2, "bottom");
        b.base = Some("main".into());
        g.pulls.insert(("m0x6A/rubato".into(), top.into()), t);
        g.pulls.insert(("m0x6A/rubato".into(), bottom.into()), b);
        g.comments.insert(
            ("m0x6A/rubato".into(), 93),
            vec![comment(
                600,
                "m0x6A",
                "OWNER",
                false,
                &format!("Approved: plan 0123456789 on {bottom}"),
            )],
        );
    });
    h.pin_issue(93).await;
    // The draft on the top branch, approved in Rubato before the comment was posted.
    let text = plan("top");
    let files = vec![rubato_protocol::DraftFile {
        path: "docs/plans/93.md".into(),
        text: text.clone(),
    }];
    rubato_server::plan_drafts::on_draft(
        &h.app,
        &rubato_protocol::DraftBundle {
            launch_id: Uuid::from_u128(1),
            session_id: None,
            issue: IssueRef::new("m0x6A/rubato", 93),
            branch: top.into(),
            bundle_hash: rubato_protocol::bundle_hash(
                "docs/plans/93.md",
                &[("docs/plans/93.md".into(), text.clone())],
            ),
            files,
            missing: vec![],
            refused: None,
            at: chrono::Utc::now(),
        },
        "m0x6A",
    )
    .await;
    let r = h
        .http
        .post(format!(
            "{}{}",
            h.url,
            rubato_protocol::approve::routes::PLAN_DRAFT_APPROVE
        ))
        .header("x-rubato-dev-user", "teammate")
        .json(&rubato_protocol::DraftApproveRequest {
            over_changes: vec![],
            repo: "m0x6A/rubato".into(),
            number: 93,
            branch: top.into(),
            plan_sha: rubato_server::plans::approval_hash(&text),
            rev: None,
            summary: String::new(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201, "{:?}", r.text().await);
    // The first tick reads the comment after choosing the branch; the second has it stored.
    for tick in ["first", "second"] {
        tasks::poll_once(&h.app).await.unwrap();
        let ov = h.overview("m0x6A").await;
        let one = ov.issues.iter().find(|i| i.issue.number == 93).unwrap();
        assert_eq!(
            one.plan.as_ref().and_then(|p| p.git_ref.as_deref()),
            Some(top),
            "{tick} tick: the bottom of the stack and the newer comment both name {bottom}"
        );
    }
    let approval = rubato_server::approve::approvals(
        &h.app,
        &rubato_server::kernel::tenancy::TenantId::default_tenant(),
    )
    .await
    .unwrap();
    assert_eq!(
        approval.counted.len(),
        2,
        "the comment counts: before the cutover"
    );
}

/// ADR 0054: the overview says whether plans are approved in Rubato, so the web offers Approve
/// on the draft only where the server takes it, and Accept plan only where it posts.
#[tokio::test]
async fn the_overview_carries_the_cutover_only_when_one_is_set() {
    let h = harness().await;
    let ov = h.overview("m0x6A").await;
    assert_eq!(ov.comment_approvals_until, None);
    let v = serde_json::to_value(&ov).unwrap();
    assert!(
        v.get("comment_approvals_until").is_none(),
        "unset, the field is not on the wire: the golden overview is unchanged"
    );
    let at = chrono::DateTime::parse_from_rfc3339("2026-11-20T10:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let h = harness_with(|c| c.comment_approvals_until = Some(at)).await;
    assert_eq!(h.overview("m0x6A").await.comment_approvals_until, Some(at));
}

/// ADR 0029: an approval of the current plan counts only while the plan fits the map.
#[tokio::test]
async fn an_approval_of_a_plan_that_does_not_fit_does_not_count() {
    // A seam in Affected parts with no O-row.
    let unfit = PLAN_71.replace("| server-github | y | z | p | rubato-server |\n", "");
    let sha = rubato_server::plans::approval_hash(&unfit);
    let h = harness().await;
    h.github.with(|g| {
        g.branches
            .get_mut("m0x6A/rubato")
            .unwrap()
            .push(("issue/71-plan".into(), "s71".into()));
        g.files.insert(
            (
                "m0x6A/rubato".into(),
                "docs/plans/71.md".into(),
                "issue/71-plan".into(),
            ),
            unfit.clone(),
        );
        g.comments.insert(
            ("m0x6A/rubato".into(), 71),
            vec![comment(
                1,
                "teammate",
                "MEMBER",
                false,
                &format!("Approved: plan {}", &sha[..10]),
            )],
        );
    });
    h.pin_issue(71).await;
    tasks::poll_once(&h.app).await.unwrap();
    let ov = h.overview("m0x6A").await;
    let one = ov.issues.iter().find(|i| i.issue.number == 71).unwrap();
    let fit = one.fit.as_ref().expect("a fit for a plan");
    assert!(!fit.fits);
    assert_eq!(
        fit.reasons,
        [rubato_protocol::FitReason::MissingORow {
            seam: "server-github".into()
        }]
    );
    assert_eq!(
        one.approval.as_ref().map(|a| a.version),
        Some(rubato_protocol::ApprovalVersion::DoesNotFit)
    );
    assert!(ov.findings.iter().any(|f| matches!(
        f,
        rubato_protocol::Finding::ApprovedWithoutFit { issue } if issue.number == 71
    )));
}

// ---- Issue #80: accept a plan in Rubato, as the person (ADR 0030) ----

const TOKEN_KEY: &str = "0707070707070707070707070707070707070707070707070707070707070707";

/// A harness that keeps tokens: an App (the fake port still answers) with a token key.
async fn accepting_harness() -> Harness {
    harness_with(|c| {
        c.github_app = Some(rubato_server::kernel::config::GitHubApp {
            app_id: 1,
            private_key: "unused".into(),
        });
        c.token_key = Some(rubato_server::kernel::config::TokenKey::from_hex(TOKEN_KEY).unwrap());
        c.github_client_id = Some("Iv1.test".into());
        c.github_client_secret = Some("secret".into());
    })
    .await
}

async fn give_token(h: &Harness, login: &str, expires_in_secs: i64) {
    let kept = rubato_server::auth::keep_token(
        &h.app,
        login,
        &rubato_server::auth::Granted {
            access: format!("tok-{login}"),
            expires_in: Some(chrono::Duration::seconds(expires_in_secs)),
            refresh: Some(format!("ghr-{login}-1")),
            refresh_expires_in: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(kept, None);
}

/// Plan #71 (fits) on `issue/71-plan`, pinned, polled once. Returns its approval hash.
async fn fitting_plan_71(h: &Harness, text: &str) -> String {
    h.github.with(|g| {
        g.branches
            .get_mut("m0x6A/rubato")
            .unwrap()
            .push(("issue/71-plan".into(), "s71".into()));
        g.files.insert(
            (
                "m0x6A/rubato".into(),
                "docs/plans/71.md".into(),
                "issue/71-plan".into(),
            ),
            text.to_owned(),
        );
    });
    h.pin_issue(71).await;
    tasks::poll_once(&h.app).await.unwrap();
    rubato_server::plans::approval_hash(text)
}

async fn accept(h: &Harness, as_user: &str, sha: &str) -> (u16, serde_json::Value) {
    let r = h
        .http
        .post(format!(
            "{}{}",
            h.url,
            rubato_protocol::approve::routes::PLAN_APPROVE
        ))
        .header("x-rubato-dev-user", as_user)
        .json(&rubato_protocol::ApproveRequest {
            issue: IssueRef::new("m0x6A/rubato", 71),
            sha: sha.to_owned(),
        })
        .send()
        .await
        .unwrap();
    (r.status().as_u16(), r.json().await.unwrap_or_default())
}

fn posts(h: &Harness) -> usize {
    h.github
        .calls()
        .iter()
        .filter(|(k, _)| *k == "comment_as")
        .count()
}

#[tokio::test]
async fn accept_is_refused_and_posts_nothing_unless_it_should() {
    let h = accepting_harness().await;
    let mut checked = 0;
    // No plan yet.
    let (status, body) = accept(&h, "teammate", "abc1234").await;
    assert_eq!((status, body["reason"].as_str()), (409, Some("no_plan")));
    checked += 1;

    let sha = fitting_plan_71(&h, PLAN_71).await;
    // A sha the person did not see now.
    let (status, body) = accept(&h, "teammate", "0123456789abcdef").await;
    assert_eq!(
        (status, body["reason"].as_str()),
        (409, Some("plan_changed"))
    );
    assert_eq!(body["current_sha"].as_str(), Some(sha.as_str()));
    checked += 1;
    // No token for this person.
    let (status, body) = accept(&h, "teammate", &sha).await;
    assert_eq!(
        (status, body["reason"].as_str()),
        (409, Some("needs_github_authorization"))
    );
    checked += 1;

    // A plan that does not fit.
    let h2 = accepting_harness().await;
    give_token(&h2, "teammate", 8 * 3600).await;
    let unfit = PLAN_71.replace("| server-github | y | z | p | rubato-server |\n", "");
    let sha2 = fitting_plan_71(&h2, &unfit).await;
    let (status, body) = accept(&h2, "teammate", &sha2).await;
    assert_eq!(
        (status, body["reason"].as_str()),
        (409, Some("plan_does_not_fit"))
    );
    assert_eq!(body["reasons"][0]["kind"].as_str(), Some("missing_o_row"));
    checked += 1;

    assert_eq!(posts(&h) + posts(&h2), 0, "a refusal posts nothing");
    println!("checked {checked} refusals");
}

#[tokio::test]
async fn accept_posts_once_as_the_person_and_counts_on_the_next_poll() {
    let h = accepting_harness().await;
    give_token(&h, "teammate", 8 * 3600).await;
    let sha = fitting_plan_71(&h, PLAN_71).await;

    // Two at once, then a third: one comment.
    let (a, b) = tokio::join!(accept(&h, "teammate", &sha), accept(&h, "teammate", &sha));
    let (c, _) = accept(&h, "teammate", &sha).await;
    assert!(
        [a.0, b.0, c].iter().all(|s| *s == 200 || *s == 202),
        "{a:?} {b:?} {c}"
    );
    assert_eq!(posts(&h), 1, "one intent, one comment");
    assert_eq!(
        a.1["body"]
            .as_str()
            .map(|s| s.lines().next().unwrap().to_owned()),
        Some(format!("Approved: plan {sha} on issue/71-plan"))
    );

    tasks::poll_once(&h.app).await.unwrap();
    let ov = h.overview("teammate").await;
    let one = ov.issues.iter().find(|i| i.issue.number == 71).unwrap();
    let approval = one
        .approval
        .as_ref()
        .expect("the posted comment is read back");
    assert_eq!(
        approval.record.author, "teammate",
        "authored by the person, not the App"
    );
    assert_eq!(approval.version, rubato_protocol::ApprovalVersion::Current);

    // Another person approving the same plan is their own approval.
    give_token(&h, "other", 8 * 3600).await;
    let (s, _) = accept(&h, "other", &sha).await;
    assert_eq!(s, 200);
    assert_eq!(posts(&h), 2);
}

#[tokio::test]
async fn a_timed_out_accept_is_found_and_a_refused_one_can_be_pressed_again() {
    let h = accepting_harness().await;
    give_token(&h, "teammate", 8 * 3600).await;
    let sha = fitting_plan_71(&h, PLAN_71).await;

    h.github.with(|g| g.comment_times_out = true);
    let (s, body) = accept(&h, "teammate", &sha).await;
    assert_eq!((s, body["state"].as_str()), (202, Some("opening")));
    let (s, _) = accept(&h, "teammate", &sha).await;
    assert_eq!(s, 202, "a retry finds the opening row and does not post");
    assert_eq!(posts(&h), 1);
    tasks::poll_once(&h.app).await.unwrap(); // reads the comment, then reconciles
    let (s, body) = accept(&h, "teammate", &sha).await;
    assert_eq!((s, body["state"].as_str()), (200, Some("posted")));
    assert!(
        body["comment_url"]
            .as_str()
            .is_some_and(|u| u.contains("issuecomment"))
    );

    let h = accepting_harness().await;
    give_token(&h, "teammate", 8 * 3600).await;
    let sha = fitting_plan_71(&h, PLAN_71).await;
    h.github.with(|g| g.comment_refused = Some(403));
    let (s, body) = accept(&h, "teammate", &sha).await;
    assert_eq!(
        (s, body["reason"].as_str(), body["status"].as_u64()),
        (502, Some("github_refused"), Some(403))
    );
    h.github.with(|g| g.comment_refused = None);
    let (s, _) = accept(&h, "teammate", &sha).await;
    assert_eq!(s, 200, "a definite refusal leaves no row behind");
    assert_eq!(posts(&h), 2);
}

#[tokio::test]
async fn me_says_whether_rubato_can_act_as_you() {
    let plain = harness().await;
    let me: rubato_protocol::Me = plain
        .http
        .get(format!(
            "{}{}",
            plain.url,
            rubato_protocol::auth::routes::ME
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!me.can_act_on_github);
    assert_eq!(me.cannot_act_reason.as_deref(), Some("oauth_only"));

    let h = accepting_harness().await;
    let me = |h: &Harness| {
        let req = h
            .http
            .get(format!("{}{}", h.url, rubato_protocol::auth::routes::ME))
            .header("x-rubato-dev-user", "teammate");
        async move {
            req.send()
                .await
                .unwrap()
                .json::<rubato_protocol::Me>()
                .await
                .unwrap()
        }
    };
    let before = me(&h).await;
    assert_eq!(
        (
            before.can_act_on_github,
            before.cannot_act_reason.as_deref()
        ),
        (false, Some("log_in_again"))
    );
    give_token(&h, "teammate", 8 * 3600).await;
    assert!(me(&h).await.can_act_on_github);
}

/// A stand-in for github.com's token endpoint, `/user` and `/user/installations`: counts
/// refreshes, answers `bad_refresh_token` for a refresh token it has already rotated.
async fn token_stub() -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
    use axum::routing::{get, post};
    let seen: Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let log = seen.clone();
    let router = axum::Router::new()
        .route(
            "/login/oauth/access_token",
            post(move |body: String| {
                let log = log.clone();
                async move {
                    let mut l = log.lock().unwrap();
                    l.push(body.clone());
                    let n = l.len();
                    // A refresh token is good once (App refresh tokens rotate).
                    let reused = body.contains("grant_type=refresh_token")
                        && l[..n - 1].iter().any(|b| b == &body);
                    if reused || body.contains("refresh_token=ghr-revoked") {
                        return axum::Json(serde_json::json!({"error": "bad_refresh_token"}));
                    }
                    axum::Json(serde_json::json!({
                        "access_token": format!("tok-teammate-{n}"),
                        "expires_in": 28800,
                        "refresh_token": format!("ghr-teammate-{}", n + 1),
                        "refresh_token_expires_in": 15897600,
                        "token_type": "bearer"
                    }))
                }
            }),
        )
        .route(
            "/user",
            get(|| async { axum::Json(serde_json::json!({"login": "teammate", "id": 7})) }),
        )
        .route(
            "/user/installations",
            get(|| async { axum::Json(serde_json::json!({"installations": [{"id": 34}]})) }),
        );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (format!("http://{addr}"), seen)
}

#[tokio::test]
async fn login_keeps_the_token_and_refresh_is_single_flight_with_compare_and_delete() {
    let (stub, seen) = token_stub().await;
    let h = harness_with(|c| {
        c.github_app = Some(rubato_server::kernel::config::GitHubApp {
            app_id: 1,
            private_key: "unused".into(),
        });
        c.token_key = Some(rubato_server::kernel::config::TokenKey::from_hex(TOKEN_KEY).unwrap());
        c.github_client_id = Some("Iv1.test".into());
        c.github_client_secret = Some("secret".into());
        c.github_web_url = Some(stub.clone());
        c.github_api_url = Some(stub.clone());
        c.dev_user = None;
    })
    .await;

    let no_redirects = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    // ADR 0088: nobody has invited GitHub user 7, so the callback makes no session and keeps
    // nothing of the login.
    h.app
        .set_admission(Arc::new(rubato_server::admin::Admission));
    let r = no_redirects
        .get(format!("{}/auth/github/callback?code=c0&state=s0", h.url))
        .header("cookie", "rubato_oauth_state=s0")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    assert!(r.text().await.unwrap().contains("not been invited"));
    for table in ["web_sessions", "user_tokens", "users"] {
        let n: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(&h.app.db)
            .await
            .unwrap();
        assert_eq!(n, 0, "{table}: a refused login leaves nothing");
    }
    invite(&h.app, "teammate", 7).await;

    // The callback: the token from the exchange is kept, as an App with expiring tokens.
    let r = no_redirects
        .get(format!("{}/auth/github/callback?code=c1&state=s1", h.url))
        .header("cookie", "rubato_oauth_state=s1")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 303, "{:?}", r.text().await);
    assert!(
        rubato_server::auth::can_act(&h.app, "teammate")
            .await
            .is_ok()
    );

    // The sweep keeps a token while a session counts, and drops it after.
    assert_eq!(rubato_server::auth::sweep_tokens(&h.app).await.unwrap(), 0);
    sqlx::query("DELETE FROM web_sessions")
        .execute(&h.app.db)
        .await
        .unwrap();
    assert_eq!(rubato_server::auth::sweep_tokens(&h.app).await.unwrap(), 1);
    assert!(
        rubato_server::auth::can_act(&h.app, "teammate")
            .await
            .is_err()
    );

    // Near expiry, two at once: one refresh call; both get the new token.
    let kept = rubato_server::auth::keep_token(
        &h.app,
        "teammate",
        &rubato_server::auth::Granted {
            access: "tok-old".into(),
            expires_in: Some(chrono::Duration::seconds(60)),
            refresh: Some("ghr-teammate-a".into()),
            refresh_expires_in: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(kept, None);
    let before = seen.lock().unwrap().len();
    let (a, b) = tokio::join!(
        rubato_server::auth::access_token(&h.app, "teammate"),
        rubato_server::auth::access_token(&h.app, "teammate")
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a, b);
    assert_ne!(a, "tok-old");
    assert_eq!(
        seen.lock().unwrap().len() - before,
        1,
        "single-flight: one refresh"
    );

    // A rejected refresh token drops the row; the person is asked to log in again.
    rubato_server::auth::keep_token(
        &h.app,
        "teammate",
        &rubato_server::auth::Granted {
            access: "tok-old".into(),
            expires_in: Some(chrono::Duration::seconds(60)),
            refresh: Some("ghr-revoked".into()),
            refresh_expires_in: None,
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        rubato_server::auth::access_token(&h.app, "teammate").await,
        Err(rubato_server::auth::TokenError::Rejected)
    ));
    assert!(
        rubato_server::auth::can_act(&h.app, "teammate")
            .await
            .is_err()
    );
}

// ----- issue #82, PR 1: open pull requests of every map repo (ADR 0034) ----------------------

impl Harness {
    /// The map names `extra` repos besides `m0x6A/rubato`; reloaded at a new version.
    async fn map_with_repos(&self, extra: &[&str]) {
        let listed: String = extra.iter().map(|r| format!("  - name: {r}\n")).collect();
        self.github.with(|g| {
            let key = (
                "m0x6A/rubato".to_string(),
                "docs/design/rubato-map.yml".to_string(),
                "main".to_string(),
            );
            let yaml = g.files[&key].replacen("repos:\n", &format!("repos:\n{listed}"), 1);
            g.files.insert(key, yaml);
            let b = g.branches.get_mut("m0x6A/rubato").unwrap();
            b.iter_mut().find(|(n, _)| n == "main").unwrap().1 = "mapsha-82".into();
        });
        map::reload(&self.app).await.unwrap();
    }

    fn open_pull_in(&self, repo: &str, branch: &str, number: u64, sha: &str) {
        self.github.with(|g| {
            let mut pr = open_pull(number, sha);
            pr.title = format!("PR {number}");
            pr.author = "m0x6A".into();
            pr.base = Some("main".into());
            g.pulls.insert((repo.into(), branch.into()), pr);
        });
    }

    fn pulls_of(ov: &Overview, repo: &str) -> rubato_protocol::RepoPulls {
        ov.pulls
            .iter()
            .find(|r| r.repo == repo)
            .cloned()
            .unwrap_or_else(|| panic!("no listing for {repo}"))
    }
}

/// ADR 0034: every map repo is listed once per tick, tracked issue or not; the per-issue pass
/// reuses that listing. Fails on purpose if any repo is listed twice.
#[tokio::test]
async fn every_map_repo_is_listed_once_per_tick() {
    let h = harness().await;
    h.map_with_repos(&["m0x6A/alpha", "m0x6A/beta"]).await;
    let mut poller = tasks::Poller::default();
    h.github.with(|g| g.calls.clear());
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    let mut listed = h.call_args("open_pulls");
    listed.sort();
    assert_eq!(listed, ["m0x6A/alpha", "m0x6A/beta", "m0x6A/rubato"]);

    // A tracked issue with a pull request in one of them: still one listing per repo.
    h.working_issue(9, true);
    h.pin_issue(9).await;
    h.github.with(|g| g.calls.clear());
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    let listed = h.call_args("open_pulls");
    assert_eq!(
        listed.len(),
        3,
        "one listing per map repo, shared: {listed:?}"
    );
    assert!(
        h.call_args("pull_for_branch").is_empty(),
        "the shared listing had the branch"
    );
    println!("checked {} listings over 2 ticks", 3 + listed.len());
}

/// Every open pull request of every map repo reaches the overview with the issue its branch
/// names; the repo row counts them; a tracked issue's pull request shows the checks read for
/// that issue, not a copy.
#[tokio::test]
async fn open_pulls_reach_the_overview_with_their_issue() {
    let h = harness().await;
    h.map_with_repos(&["m0x6A/alpha"]).await;
    h.open_pull_in("m0x6A/alpha", "issue/5-thing", 7, "a7");
    h.open_pull_in("m0x6A/alpha", "fix-typo", 8, "a8");
    h.working_issue(9, true);
    h.pin_issue(9).await;
    h.github.with(|g| {
        g.checks.insert("s9".into(), ChecksStatus::Red);
    });
    let mut poller = tasks::Poller::default();
    poller.tick(&h.app, tasks::Lane::Full).await.unwrap();
    let ov = h.overview("m0x6A").await;

    let alpha = Harness::pulls_of(&ov, "m0x6A/alpha");
    assert!(alpha.listed_at.is_some() && alpha.error.is_none() && !alpha.truncated);
    assert_eq!(alpha.pulls.len(), 2);
    let p7 = alpha.pulls.iter().find(|p| p.number == 7).unwrap();
    assert_eq!(p7.issue, Some(IssueRef::new("m0x6A/alpha", 5)));
    assert_eq!(
        (p7.title.as_str(), p7.author.as_str(), p7.base.as_str()),
        ("PR 7", "m0x6A", "main")
    );
    assert_eq!(
        alpha.pulls.iter().find(|p| p.number == 8).unwrap().issue,
        None
    );

    let rubato = Harness::pulls_of(&ov, "m0x6A/rubato");
    let tracked = rubato
        .pulls
        .iter()
        .find(|p| p.branch == "issue/9-x")
        .unwrap();
    assert_eq!(
        tracked.checks,
        Some(ChecksStatus::Red),
        "from pull_requests"
    );
    let row = |repo: &str| ov.repos.iter().find(|r| r.repo == repo).unwrap().open_pulls;
    assert_eq!((row("m0x6A/alpha"), row("m0x6A/rubato")), (2, 1));
    println!(
        "checked {} pull requests in 2 repos",
        alpha.pulls.len() + rubato.pulls.len()
    );
}

/// ADR 0034: checks of a pull request no tracked issue owns are read on the full lane while
/// they are due, never on the fast lane, and not again once finished at the same head. Fails on
/// purpose if a pending run is never read again (a stale "pending" forever).
#[tokio::test]
async fn untracked_pull_checks_are_read_until_finished() {
    let h = harness().await;
    h.map_with_repos(&["m0x6A/alpha"]).await;
    h.open_pull_in("m0x6A/alpha", "issue/5-thing", 7, "a7");
    h.working_issue(9, true);
    h.pin_issue(9).await;
    h.github.with(|g| {
        g.checks.insert("a7".into(), ChecksStatus::Pending);
    });
    let mut poller = tasks::Poller::default();
    let checks_of = |h: &Harness, sha: &str| {
        h.call_args("checks")
            .iter()
            .filter(|a| a.ends_with(sha))
            .count()
    };
    let mut seen = Vec::new();
    for (lane, status_before) in [
        (tasks::Lane::Full, None),
        (tasks::Lane::Fast, None),
        (tasks::Lane::Full, None),
        (tasks::Lane::Full, Some(ChecksStatus::Green)),
        (tasks::Lane::Full, None),
    ] {
        if let Some(s) = status_before {
            h.github.with(|g| {
                g.checks.insert("a7".into(), s);
            });
        }
        h.github.with(|g| g.calls.clear());
        poller.tick(&h.app, lane).await.unwrap();
        seen.push(checks_of(&h, "a7"));
    }
    assert_eq!(
        seen,
        [1, 0, 1, 1, 0],
        "pending is read again; green at the same head is not"
    );
    let ov = h.overview("m0x6A").await;
    let p7 = Harness::pulls_of(&ov, "m0x6A/alpha").pulls[0].clone();
    assert_eq!(p7.checks, Some(ChecksStatus::Green));

    // The head moves: read again on the next full tick.
    h.open_pull_in("m0x6A/alpha", "issue/5-thing", 7, "a7b");
    h.github.with(|g| {
        g.checks.insert("a7b".into(), ChecksStatus::Red);
        g.calls.clear();
    });
    poller.tick(&h.app, tasks::Lane::Full).await.unwrap();
    assert_eq!(checks_of(&h, "a7b"), 1);
    // The tracked issue's pull request is never read by this pass: only its own per-issue read.
    assert_eq!(checks_of(&h, "s9"), 1);
    println!("checked {} ticks of check reads", seen.len() + 1);
}

/// A cut listing still lists what it has and says so, and tracked issues fall back to
/// `pull_for_branch`; a failed listing keeps the last rows and records why.
#[tokio::test]
async fn a_cut_or_failed_pull_listing_is_said_and_tracked_issues_fall_back() {
    let h = harness().await;
    h.working_issue(9, true);
    h.pin_issue(9).await;
    h.github.with(|g| {
        g.open_pulls_truncated = true;
        g.calls.clear();
    });
    let mut poller = tasks::Poller::default();
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    assert_eq!(h.call_args("open_pulls").len(), 1, "once per repo");
    assert_eq!(h.call_args("pull_for_branch"), ["m0x6A/rubato issue/9-x"]);
    assert_eq!(h.state_of(9).await, ProgressState::InReview);
    let ov = h.overview("m0x6A").await;
    let rubato = Harness::pulls_of(&ov, "m0x6A/rubato");
    assert!(rubato.truncated);
    assert_eq!(rubato.pulls.len(), 1);

    h.github.with(|g| {
        g.open_pulls_truncated = false;
        g.open_pulls_error = Some("boom".into());
    });
    poller.tick(&h.app, tasks::Lane::Fast).await.unwrap();
    let ov = h.overview("m0x6A").await;
    let rubato = Harness::pulls_of(&ov, "m0x6A/rubato");
    assert!(rubato.error.as_deref().is_some_and(|e| e.contains("boom")));
    assert_eq!(rubato.pulls.len(), 1, "last good rows kept");
    assert!(rubato.listed_at.is_some());
    println!("checked a cut and a failed listing");
}

/// Plan 103: snapshots received 20 minutes apart for one issue, with the given spend per
/// session in each, and the issue's `spend_history` read back from the overview.
async fn spend_line(per_snapshot: &[&[f64]]) -> Vec<rubato_protocol::SpendPoint> {
    use chrono::TimeZone;
    let h = harness().await;
    let (companion_id, token) = h.pair("m0x6A").await;
    let mut ws = h.connect(&token).await;
    let hello = with_companion(Harness::fixture("companion_hello.json"), companion_id);
    assert!(matches!(
        send(&mut ws, &hello).await,
        ServerMessage::Welcome { .. }
    ));
    let issue = IssueRef::new("m0x6A/rubato", 103);
    let t0 = chrono::Utc.with_ymd_and_hms(2026, 11, 13, 8, 0, 0).unwrap();
    for (i, spends) in per_snapshot.iter().enumerate() {
        let mut env = with_companion(Harness::fixture("companion_sessions.json"), companion_id);
        env.seq = 10 + i as u64;
        let CompanionMessage::Sessions { sessions } = &mut env.message else {
            panic!("fixture")
        };
        let template = sessions[0].clone();
        *sessions = spends
            .iter()
            .enumerate()
            .map(|(k, usd)| {
                let mut s = template.clone();
                s.session_id = Some(format!("s{k}"));
                s.issue = Some(issue.clone());
                s.spend_usd = Some(*usd);
                s
            })
            .collect();
        h.app
            .clock
            .set(t0 + chrono::Duration::minutes(20 * i as i64));
        assert!(matches!(
            send(&mut ws, &env).await,
            ServerMessage::Ack { .. }
        ));
    }
    let ov = h.overview("m0x6A").await;
    let summary = ov
        .issues
        .iter()
        .find(|s| s.issue == issue)
        .expect("the issue is in the overview");
    summary.spend_history.clone()
}

#[tokio::test]
async fn spend_history_rises_with_each_snapshot() {
    let line = spend_line(&[&[1.0], &[2.5], &[4.0]]).await;
    let usd: Vec<f64> = line.iter().map(|p| p.usd).collect();
    assert_eq!(usd, [1.0, 2.5, 4.0], "{line:?}");
    assert!(line.windows(2).all(|w| w[0].at < w[1].at), "oldest first");
    println!("checked {} points", line.len());
}

/// The must-fail variant: a point written per session instead of summed ends at one session's
/// spend, not the issue's.
#[tokio::test]
async fn spend_history_sums_two_sessions_on_the_issue() {
    let line = spend_line(&[&[1.0, 0.5], &[2.5, 0.5], &[4.0, 1.0]]).await;
    let usd: Vec<f64> = line.iter().map(|p| p.usd).collect();
    assert_eq!(usd, [1.5, 3.0, 5.0], "{line:?}");
}

// ---- #122 PR 7: the handoff and its link comment (ADR 0055, design §D7) ----

/// Accepting as a person is possible (an App, a token key) and the cutover is an hour ago.
async fn handoff_harness() -> Harness {
    harness_with(|c| {
        c.github_app = Some(rubato_server::kernel::config::GitHubApp {
            app_id: 1,
            private_key: "unused".into(),
        });
        c.token_key = Some(rubato_server::kernel::config::TokenKey::from_hex(TOKEN_KEY).unwrap());
        c.github_client_id = Some("Iv1.test".into());
        c.github_client_secret = Some("secret".into());
        c.comment_approvals_until = Some(chrono::Utc::now() - chrono::Duration::hours(1));
    })
    .await
}

fn plan_94() -> String {
    PLAN_49.replace("#1", "#94")
}

/// The draft of #94 on `issue/94-x`, owned by m0x6A, approved in Rubato by teammate with a
/// summary. Returns the approval.
async fn approved_94(h: &Harness) -> rubato_protocol::DraftApproveResponse {
    let text = plan_94();
    rubato_server::plan_drafts::on_draft(
        &h.app,
        &rubato_protocol::DraftBundle {
            launch_id: Uuid::from_u128(1),
            session_id: None,
            issue: IssueRef::new("m0x6A/rubato", 94),
            branch: "issue/94-x".into(),
            bundle_hash: rubato_protocol::bundle_hash(
                "docs/plans/94.md",
                &[("docs/plans/94.md".into(), text.clone())],
            ),
            files: vec![rubato_protocol::DraftFile {
                path: "docs/plans/94.md".into(),
                text: text.clone(),
            }],
            missing: vec![],
            refused: None,
            at: chrono::Utc::now(),
        },
        "m0x6A",
    )
    .await;
    let r = h
        .http
        .post(format!(
            "{}{}",
            h.url,
            rubato_protocol::approve::routes::PLAN_DRAFT_APPROVE
        ))
        .header("x-rubato-dev-user", "teammate")
        .json(&rubato_protocol::DraftApproveRequest {
            over_changes: vec![],
            repo: "m0x6A/rubato".into(),
            number: 94,
            branch: "issue/94-x".into(),
            plan_sha: rubato_server::plans::approval_hash(&text),
            rev: None,
            summary: "We kept the table as it was.".into(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    r.json().await.unwrap()
}

/// The plan as `plan.ts handoff` commits it: the approval record in the front matter, for
/// `by` at the approval's second.
fn handed_off(a: &rubato_protocol::DraftApproveResponse, by: &str) -> String {
    plan_94().replacen(
        "issue: m0x6A/rubato#94\n",
        &format!(
            "issue: m0x6A/rubato#94\napproved_by: {by}\napproved_at: {}\napproved_sha: {}\n",
            a.approved_at.format("%Y-%m-%dT%H:%M:%SZ"),
            a.plan_sha
        ),
        1,
    )
}

/// Put `text` on `issue/94-x` at head `sha`, and track #94.
async fn on_branch_94(h: &Harness, text: &str, sha: &str) {
    h.github.with(|g| {
        let b = g.branches.get_mut("m0x6A/rubato").unwrap();
        b.retain(|(n, _)| n != "issue/94-x");
        b.push(("issue/94-x".into(), sha.into()));
        g.files.insert(
            (
                "m0x6A/rubato".into(),
                "docs/plans/94.md".into(),
                "issue/94-x".into(),
            ),
            text.to_owned(),
        );
    });
}

fn link_posts(h: &Harness) -> Vec<String> {
    h.call_args("comment_as")
        .into_iter()
        .filter(|a| a.starts_with("m0x6A/rubato#94 "))
        .collect()
}

async fn findings_94(h: &Harness) -> Vec<Finding> {
    h.overview("m0x6A")
        .await
        .findings
        .into_iter()
        .filter(|f| serde_json::to_value(f).unwrap()["issue"]["number"] == 94)
        .collect()
}

/// ADR 0055: once the handoff commit is on the branch, the link comment is posted once as the
/// approver, naming the commit the plan was read at. A building agent pushing after it, so the
/// head moves, makes no second comment.
#[tokio::test]
async fn the_link_comment_is_posted_once_over_two_ticks_while_the_head_moves() {
    let h = handoff_harness().await;
    give_token(&h, "teammate", 8 * 3600).await;
    let a = approved_94(&h).await;
    h.pin_issue(94).await;
    // Before the handoff: the plan is not on the branch, nothing to link.
    tasks::poll_once(&h.app).await.unwrap();
    assert!(link_posts(&h).is_empty());

    on_branch_94(&h, &handed_off(&a, "teammate"), "h1").await;
    tasks::poll_once(&h.app).await.unwrap();
    let posts = link_posts(&h);
    assert_eq!(posts.len(), 1, "{posts:?}");
    let body = &posts[0];
    assert!(
        body.contains(
            "Plan approved in Rubato: [docs/plans/94.md at h1](https://github.com/m0x6A/rubato/blob/h1/docs/plans/94.md)"
        ),
        "the permalink names the commit read: {body}"
    );
    assert!(body.contains("Approved by teammate at "), "{body}");
    assert!(!body.contains("@teammate"), "nobody is notified");
    assert!(body.contains("We kept the table as it was."));
    assert!(body.contains(&format!("Rubato-Approval: {}", a.approval_id)));

    // The agent goes on building and pushes: the head moves, the plan stays.
    on_branch_94(&h, &handed_off(&a, "teammate"), "h2").await;
    tasks::poll_once(&h.app).await.unwrap();
    tasks::poll_once(&h.app).await.unwrap();
    assert_eq!(link_posts(&h).len(), 1, "one link comment per approval");
    let ov = h.overview("m0x6A").await;
    let one = ov.issues.iter().find(|i| i.issue.number == 94).unwrap();
    assert_eq!(
        one.approval.as_ref().map(|s| s.version),
        Some(rubato_protocol::ApprovalVersion::Current)
    );
    assert!(
        findings_94(&h).await.is_empty(),
        "{:?}",
        findings_94(&h).await
    );
}

/// ADR 0055: a post whose outcome is unknown stays `opening`; the comments pass finds it by its
/// `Rubato-Approval:` line from the approver, and it is never posted again on its own. One that
/// is never found is `LinkCommentWaiting` after 30 minutes, still not posted again.
#[tokio::test]
async fn an_unknown_link_comment_is_found_by_its_line_and_never_posted_again() {
    let h = handoff_harness().await;
    give_token(&h, "teammate", 8 * 3600).await;
    let a = approved_94(&h).await;
    h.pin_issue(94).await;
    on_branch_94(&h, &handed_off(&a, "teammate"), "h1").await;
    h.github.with(|g| g.comment_times_out = true);
    tasks::poll_once(&h.app).await.unwrap(); // posts; GitHub does not answer
    h.github.with(|g| g.comment_times_out = false);
    tasks::poll_once(&h.app).await.unwrap(); // reads the comment, settles the row
    tasks::poll_once(&h.app).await.unwrap();
    assert_eq!(link_posts(&h).len(), 1);
    h.app
        .clock
        .set(chrono::Utc::now() + chrono::Duration::minutes(31));
    assert!(
        !findings_94(&h)
            .await
            .iter()
            .any(|f| matches!(f, Finding::LinkCommentWaiting { .. })),
        "found, so not waiting"
    );

    // Never found: the comment did not land.
    let h = handoff_harness().await;
    give_token(&h, "teammate", 8 * 3600).await;
    let a = approved_94(&h).await;
    h.pin_issue(94).await;
    on_branch_94(&h, &handed_off(&a, "teammate"), "h1").await;
    h.github.with(|g| g.comment_times_out = true);
    tasks::poll_once(&h.app).await.unwrap();
    h.github.with(|g| {
        g.comment_times_out = false;
        g.comments.remove(&("m0x6A/rubato".into(), 94));
    });
    tasks::poll_once(&h.app).await.unwrap();
    assert!(findings_94(&h).await.is_empty(), "not yet 30 minutes");
    h.app
        .clock
        .set(chrono::Utc::now() + chrono::Duration::minutes(31));
    tasks::poll_once(&h.app).await.unwrap();
    assert_eq!(link_posts(&h).len(), 1, "never posted again on its own");
    assert_eq!(
        findings_94(&h).await,
        vec![Finding::LinkCommentWaiting {
            issue: IssueRef::new("m0x6A/rubato", 94),
            approval_id: a.approval_id,
        }]
    );
}

/// ADR 0054: keys that are not Rubato's record of that branch, or keys on a branch Rubato has no
/// approval of, are `ApprovalRecordMismatch`, and nothing is posted.
#[tokio::test]
async fn an_approval_record_that_differs_is_a_finding_and_posts_nothing() {
    let h = handoff_harness().await;
    give_token(&h, "teammate", 8 * 3600).await;
    let a = approved_94(&h).await;
    h.pin_issue(94).await;
    on_branch_94(&h, &handed_off(&a, "mallory"), "h1").await;
    tasks::poll_once(&h.app).await.unwrap();
    assert!(link_posts(&h).is_empty());
    assert_eq!(
        findings_94(&h).await,
        vec![Finding::ApprovalRecordMismatch {
            issue: IssueRef::new("m0x6A/rubato", 94),
            branch: "issue/94-x".into(),
            reason: "record_differs".into(),
        }]
    );

    // Keys on the branch of an issue nobody approved in Rubato.
    let h = handoff_harness().await;
    h.pin_issue(94).await;
    on_branch_94(&h, &handed_off(&a, "teammate"), "h1").await;
    tasks::poll_once(&h.app).await.unwrap();
    assert!(link_posts(&h).is_empty());
    assert_eq!(
        findings_94(&h).await,
        vec![Finding::ApprovalRecordMismatch {
            issue: IssueRef::new("m0x6A/rubato", 94),
            branch: "issue/94-x".into(),
            reason: "no_rubato_record".into(),
        }]
    );
}

/// ADR 0055: with no token for the approver the link waits (`LinkWaitingForApprover`), and is
/// posted on the first tick after they log in.
#[tokio::test]
async fn a_link_comment_waits_for_an_approver_with_no_token() {
    let h = handoff_harness().await;
    let a = approved_94(&h).await;
    h.pin_issue(94).await;
    on_branch_94(&h, &handed_off(&a, "teammate"), "h1").await;
    tasks::poll_once(&h.app).await.unwrap();
    tasks::poll_once(&h.app).await.unwrap();
    assert!(link_posts(&h).is_empty());
    assert_eq!(
        findings_94(&h).await,
        vec![Finding::LinkWaitingForApprover {
            issue: IssueRef::new("m0x6A/rubato", 94),
            approver: "teammate".into(),
        }]
    );
    give_token(&h, "teammate", 8 * 3600).await;
    tasks::poll_once(&h.app).await.unwrap();
    assert_eq!(link_posts(&h).len(), 1);
    assert!(findings_94(&h).await.is_empty());
}

/// With the cutover unset nothing of the handoff shows: keys on a branch are no finding.
#[tokio::test]
async fn the_handoff_findings_stay_dark_without_a_cutover() {
    let h = harness().await;
    h.pin_issue(94).await;
    let text = PLAN_49.replace("#1", "#94").replacen(
        "issue: m0x6A/rubato#94\n",
        "issue: m0x6A/rubato#94\napproved_by: x\napproved_at: 2026-11-14T08:00:00Z\napproved_sha: f3c5e84f2bf82c2a409ad90e83f3236012b1dfb9\n",
        1,
    );
    on_branch_94(&h, &text, "h1").await;
    tasks::poll_once(&h.app).await.unwrap();
    assert!(findings_94(&h).await.is_empty());
    assert!(link_posts(&h).is_empty());
}

/// Plan 122 §D5: a draft revision stored for `owner` on `branch` of issue #3, with caps in its
/// front matter.
async fn draft_on(h: &Harness, owner: &str, branch: &str, cap: f64) {
    let plan = format!(
        "---\nissue: m0x6A/rubato#3\nspend_cap_usd: {cap}\nattempt_limit: 7\n---\n## Affected parts\n| Node | Status | What changes | Seams |\n| --- | --- | --- | --- |\n| skill-rubato | affected | x | |\n"
    );
    let bundle = rubato_protocol::DraftBundle {
        launch_id: Uuid::new_v4(),
        session_id: None,
        issue: IssueRef::new("m0x6A/rubato", 3),
        branch: branch.into(),
        files: vec![rubato_protocol::DraftFile {
            path: "docs/plans/3.md".into(),
            text: plan,
        }],
        missing: vec![],
        bundle_hash: format!("h-{branch}-{cap}"),
        refused: None,
        at: chrono::Utc::now(),
    };
    rubato_server::plan_drafts::on_draft(&h.app, &bundle, owner).await;
}

/// A connected companion of `user` that announced `caps`, and issue #3 pinned.
async fn launcher(
    h: &Harness,
    user: &str,
    caps: &[&str],
) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>> {
    let (companion_id, token) = h.pair(user).await;
    let mut ws = h.connect(&token).await;
    let mut hello = with_companion(Harness::fixture("companion_hello.json"), companion_id);
    if let CompanionMessage::Hello {
        capabilities,
        user: u,
        ..
    } = &mut hello.message
    {
        *capabilities = caps.iter().map(|c| (*c).to_owned()).collect();
        *u = user.into();
    }
    let _ = send(&mut ws, &hello).await;
    ws
}

async fn pin_3(h: &Harness) {
    h.http
        .post(format!("{}{}", h.url, pin_routes::PINS))
        .json(&PinRequest {
            issue: IssueRef::new("m0x6A/rubato", 3),
            target: MapRef::node("skill-rubato"),
        })
        .send()
        .await
        .unwrap();
}

async fn launch_3(h: &Harness, user: &str, extra: serde_json::Value) -> reqwest::Response {
    let mut body = serde_json::json!({ "issue": IssueRef::new("m0x6A/rubato", 3) });
    if let (Some(b), Some(e)) = (body.as_object_mut(), extra.as_object()) {
        b.extend(e.clone());
    }
    h.http
        .post(format!("{}{}", h.url, launch_routes::LAUNCH))
        .header("x-rubato-dev-user", user)
        .json(&body)
        .send()
        .await
        .unwrap()
}

/// ADR 0053, §D5: the owner's launch resumes their draft's branch, whatever the title says now;
/// the draft's newest revision sets the caps, comes along for a companion that restores, and
/// each resumption counts as an attempt.
#[tokio::test]
async fn the_owner_resumes_a_parked_draft_on_its_branch() {
    let h = harness().await;
    let _ws = launcher(&h, "m0x6A", &["draft_restore"]).await;
    pin_3(&h).await;
    draft_on(&h, "m0x6A", "issue/3-first-title", 4.5).await;

    let r = launch_3(&h, "m0x6A", serde_json::json!({})).await;
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    let first: rubato_protocol::LaunchResponse = r.json().await.unwrap();
    let cmd = first.command;
    assert_eq!(cmd.branch, "issue/3-first-title", "not a slug of the title");
    assert_eq!(cmd.plan_path.as_deref(), Some("docs/plans/3.md"));
    assert_eq!(
        cmd.spend_cap_usd, 4.5,
        "caps from the draft's newest revision"
    );
    assert_eq!(cmd.attempt_limit, 7);
    let draft = cmd
        .draft
        .expect("the draft travels to a companion that restores");
    assert_eq!(draft.rev, 1);
    assert_eq!(draft.files[0].path, "docs/plans/3.md");

    // A second resumption is the next attempt.
    let r = launch_3(&h, "m0x6A", serde_json::json!({})).await;
    let again: rubato_protocol::LaunchResponse = r.json().await.unwrap();
    assert_eq!(again.command.attempt, cmd.attempt + 1);
}

/// #405: what a launch says follows where the plan stands. A session told to plan reviews and
/// improves the plan it finds, and on an approved one that voids the approval before the handoff
/// is typed (issue #315 lost its approval that way).
#[tokio::test]
async fn a_launch_on_an_approved_plan_is_not_told_to_plan_again() {
    const ALL: [&str; 5] = [
        "session_input",
        "draft_mirror",
        "plan_handoff",
        "draft_restore",
        "skill:0.2.0",
    ];
    const BRANCH: &str = "issue/3-first-title";
    const PLANS: &str = "size the track, write the plan";
    const WAITS: &str = "already approved, exactly as it is";
    const BUILDS: &str = "approved and handed off";
    let h = harness_with(|c| {
        c.comment_approvals_until = Some(chrono::Utc::now() - chrono::Duration::hours(1));
        c.limits.session_stale_secs = 120;
    })
    .await;
    let _ws = launcher(&h, "m0x6A", &ALL).await;
    pin_3(&h).await;
    let told = async |what: &str, want: &str| {
        let r = launch_3(&h, "m0x6A", serde_json::json!({})).await;
        assert_eq!(r.status(), 200, "{what}: {}", r.text().await.unwrap());
        let cmd = r
            .json::<rubato_protocol::LaunchResponse>()
            .await
            .unwrap()
            .command;
        let said: Vec<&str> = [PLANS, WAITS, BUILDS]
            .into_iter()
            .filter(|s| cmd.prompt.contains(s))
            .collect();
        assert_eq!(said, [want], "{what}: {}", cmd.prompt);
        assert!(!cmd.prompt.contains('{'), "{what}: {}", cmd.prompt);
        cmd
    };
    let approve = async || {
        let d = rubato_server::plan_drafts::latest_drafts(
            &h.app,
            &rubato_server::kernel::tenancy::TenantId::default_tenant(),
        )
        .await
        .unwrap()
        .remove(0);
        let r = h
            .http
            .post(format!(
                "{}{}",
                h.url,
                rubato_protocol::approve::routes::PLAN_DRAFT_APPROVE
            ))
            .json(&serde_json::json!({
                "repo": "m0x6A/rubato", "number": 3, "branch": BRANCH,
                "plan_sha": d.summary.plan_sha, "summary": "",
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 201, "{}", r.text().await.unwrap());
        r.json::<rubato_protocol::DraftApproveResponse>()
            .await
            .unwrap()
    };

    draft_on(&h, "m0x6A", BRANCH, 4.5).await;
    told("a draft nobody approved", PLANS).await;
    approve().await;
    let cmd = told("approved, not handed off", WAITS).await;
    assert_eq!(cmd.draft.expect("the approved revision comes along").rev, 1);
    draft_on(&h, "m0x6A", BRANCH, 5.5).await;
    told("changed after the approval", PLANS).await;

    // The newest revision approved, and the handoff read at the branch head.
    let a = approve().await;
    told("the newest revision approved", WAITS).await;
    let plan = |cap: &str| {
        format!(
            "---\nissue: m0x6A/rubato#3\nspend_cap_usd: {cap}\nattempt_limit: 7\napproved_by: \"{}\"\napproved_at: \"{}\"\napproved_sha: \"{}\"\n---\n## Affected parts\n| Node | Status | What changes | Seams |\n| --- | --- | --- | --- |\n| skill-rubato | affected | x | |\n",
            a.approved_by,
            a.approved_at
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            a.plan_sha
        )
    };
    let on_branch = async |text: String, sha: &str| {
        h.github.with(|g| {
            let b = g.branches.get_mut("m0x6A/rubato").unwrap();
            b.retain(|(n, _)| n != BRANCH);
            b.push((BRANCH.into(), sha.into()));
            g.files.insert(
                (
                    "m0x6A/rubato".into(),
                    "docs/plans/3.md".into(),
                    BRANCH.into(),
                ),
                text,
            );
        });
        tasks::poll_once(&h.app).await.unwrap();
    };
    on_branch(plan("5.5"), "h1").await;
    told("handed off", BUILDS).await;
    on_branch(plan("9.5"), "h2").await;
    told("edited on the branch after the handoff", PLANS).await;
}

/// ADR 0053, §D5: an older companion gets no draft in the command (it would drop the field
/// silently); the launch still goes on the draft's branch.
#[tokio::test]
async fn a_companion_that_does_not_restore_gets_no_draft() {
    let h = harness().await;
    let _ws = launcher(&h, "m0x6A", &[]).await;
    pin_3(&h).await;
    draft_on(&h, "m0x6A", "issue/3-first-title", 4.5).await;
    let r = launch_3(&h, "m0x6A", serde_json::json!({})).await;
    let cmd = r
        .json::<rubato_protocol::LaunchResponse>()
        .await
        .unwrap()
        .command;
    assert_eq!(cmd.branch, "issue/3-first-title");
    assert_eq!(cmd.draft, None);
}

/// ADR 0053, §D5: two drafts of the caller's and no branch named is 409 pass_branch; naming one
/// launches on it, and a branch outside the issue's prefix is refused.
#[tokio::test]
async fn several_drafts_need_the_branch_named() {
    let h = harness().await;
    let _ws = launcher(&h, "m0x6A", &["draft_restore"]).await;
    pin_3(&h).await;
    draft_on(&h, "m0x6A", "issue/3-one", 1.0).await;
    draft_on(&h, "m0x6A", "issue/3-two", 2.0).await;
    let r = launch_3(&h, "m0x6A", serde_json::json!({})).await;
    assert_eq!(r.status(), 409);
    let text = r.text().await.unwrap();
    assert!(text.starts_with("pass_branch: "), "{text}");
    assert!(
        text.contains("issue/3-one") && text.contains("issue/3-two"),
        "{text}"
    );

    let r = launch_3(&h, "m0x6A", serde_json::json!({ "branch": "issue/3-two" })).await;
    assert_eq!(r.status(), 200);
    let cmd = r
        .json::<rubato_protocol::LaunchResponse>()
        .await
        .unwrap()
        .command;
    assert_eq!(cmd.branch, "issue/3-two");
    assert_eq!(cmd.spend_cap_usd, 2.0);
    assert_eq!(cmd.draft.map(|d| d.files.len()), Some(1));

    let r = launch_3(&h, "m0x6A", serde_json::json!({ "branch": "issue/4-two" })).await;
    assert_eq!(r.status(), 422, "a branch of another issue");
}

/// ADR 0053, §D5: a teammate's draft stays theirs: another person's launch goes on a branch of
/// their own and carries no draft (taking a draft over is Import).
#[tokio::test]
async fn a_teammates_draft_is_not_resumed_by_someone_else() {
    let h = harness().await;
    let _mine = launcher(&h, "m0x6A", &["draft_restore"]).await;
    let _theirs = launcher(&h, "alice", &["draft_restore"]).await;
    pin_3(&h).await;
    draft_on(&h, "m0x6A", "issue/3-first-title", 4.5).await;
    let r = launch_3(&h, "alice", serde_json::json!({ "slug": "alices" })).await;
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    let cmd = r
        .json::<rubato_protocol::LaunchResponse>()
        .await
        .unwrap()
        .command;
    assert_eq!(cmd.branch, "issue/3-alices");
    assert_eq!(cmd.draft, None);
}

/// ADR 0058: issue #95 has a plan on `issue/95-hand` written outside Rubato, at head `h95`.
fn hand_written(h: &Harness, plan: &str) {
    let branch = "issue/95-hand";
    h.github.with(|g| {
        g.branches
            .get_mut("m0x6A/rubato")
            .unwrap()
            .push((branch.into(), "h95".into()));
        for r in [branch, "h95"] {
            g.files.insert(
                ("m0x6A/rubato".into(), "docs/plans/95.md".into(), r.into()),
                plan.into(),
            );
        }
        g.commit_authors.insert(
            (
                "m0x6A/rubato".into(),
                "docs/plans/95.md".into(),
                "h95".into(),
            ),
            "bob".into(),
        );
    });
}

async fn import_95(h: &Harness, user: &str) -> reqwest::Response {
    h.http
        .post(format!(
            "{}{}",
            h.url,
            rubato_protocol::plan_draft::routes::PLAN_IMPORT
        ))
        .header("x-rubato-dev-user", user)
        .json(&rubato_protocol::ImportRequest {
            repo: "m0x6A/rubato".into(),
            number: 95,
            branch: "issue/95-hand".into(),
        })
        .send()
        .await
        .unwrap()
}

/// ADR 0058: after the cutover a plan with no draft and no counted approval is outside Rubato;
/// importing a plan that fits makes a draft the importer owns, with the last committer kept as
/// its author and the files at the head as revision 1; a second import is refused; and the
/// issue may launch unpinned, placed by its plan.
#[tokio::test]
async fn a_plan_written_outside_rubato_is_imported_as_the_importers_draft() {
    let h = harness_with(|c| c.comment_approvals_until = Some(chrono::Utc::now())).await;
    hand_written(&h, &PLAN_49.replace("#1", "#95"));
    // The poll reads plans of the issues it follows: pinned once, then unpinned, it keeps
    // following #95 by its plan.
    h.pin_issue(95).await;
    tasks::poll_once(&h.app).await.unwrap();
    let r = h
        .http
        .delete(format!("{}{}", h.url, pin_routes::PINS))
        .json(&PinRequest {
            issue: IssueRef::new("m0x6A/rubato", 95),
            target: MapRef::node("rubato-server"),
        })
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    tasks::poll_once(&h.app).await.unwrap();
    let ov = h.overview("m0x6A").await;
    let one = ov
        .issues
        .iter()
        .find(|i| i.issue.number == 95)
        .expect("followed by its plan");
    assert!(one.pins.is_empty());
    assert!(
        one.outside_rubato,
        "no draft, no approval, after the cutover"
    );
    assert!(one.draft.is_none());

    let r = import_95(&h, "m0x6A").await;
    assert_eq!(r.status(), 201, "{:?}", r.text().await);
    let rubato_protocol::ImportResponse::Imported {
        draft_id,
        rev,
        original_author,
    } = r.json().await.unwrap()
    else {
        panic!("a fitting plan is imported, not rewritten")
    };
    assert_eq!(rev, 1);
    assert_eq!(original_author.as_deref(), Some("bob"));
    assert!(
        h.github
            .calls()
            .iter()
            .any(|(c, a)| *c == "last_commit_author" && a == "m0x6A/rubato docs/plans/95.md h95"),
        "one commits call at the head"
    );
    let ov = h.overview("m0x6A").await;
    let one = ov.issues.iter().find(|i| i.issue.number == 95).unwrap();
    assert!(!one.outside_rubato, "it has a draft now");
    let d = one.draft.as_ref().expect("the draft shows");
    assert_eq!(d.draft_id, draft_id);
    assert_eq!(d.owner, "m0x6A", "the importer owns it");
    assert_eq!(d.original_author.as_deref(), Some("bob"));
    assert_eq!(d.imported_from.as_deref(), Some("issue/95-hand"));

    let again = import_95(&h, "alice").await;
    assert_eq!(again.status(), 409);
    assert_eq!(
        again.json::<serde_json::Value>().await.unwrap()["reason"],
        "already_in_rubato"
    );

    // Unpinned, but its plan fits: the owner may launch, placed by the plan's parts.
    let _ws = launcher(&h, "m0x6A", &[]).await;
    let r = h
        .http
        .post(format!("{}{}", h.url, launch_routes::LAUNCH))
        .json(&serde_json::json!({ "issue": IssueRef::new("m0x6A/rubato", 95) }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    let cmd = r
        .json::<rubato_protocol::LaunchResponse>()
        .await
        .unwrap()
        .command;
    assert_eq!(cmd.branch, "issue/95-hand");
    assert_eq!(cmd.node_ids, vec!["rubato-server".to_string()]);
}

/// ADR 0058: before the cutover nothing is outside Rubato (plans are approved by comment).
#[tokio::test]
async fn nothing_is_outside_rubato_before_the_cutover() {
    let h = harness().await;
    hand_written(&h, &PLAN_49.replace("#1", "#95"));
    h.pin_issue(95).await;
    tasks::poll_once(&h.app).await.unwrap();
    let ov = h.overview("m0x6A").await;
    let one = ov.issues.iter().find(|i| i.issue.number == 95).unwrap();
    assert!(!one.outside_rubato);
}

/// ADR 0058: a plan that does not fit is rewritten by a session of the importer's on that
/// branch, told why; with no companion of theirs the launch's refusal is passed on.
#[tokio::test]
async fn a_plan_that_does_not_fit_is_rewritten_by_the_importers_session() {
    let h = harness_with(|c| c.comment_approvals_until = Some(chrono::Utc::now())).await;
    let unfit = PLAN_49
        .replace("#1", "#95")
        .replace("| rubato-server | affected |", "| nowhere | affected |");
    hand_written(&h, &unfit);
    h.pin_issue(95).await;

    let r = import_95(&h, "m0x6A").await;
    assert_eq!(
        r.status(),
        409,
        "no companion of the importer's is connected"
    );
    let v: serde_json::Value = r.json().await.unwrap();
    assert_eq!(v["reason"], "launch_refused");
    assert!(v["detail"].as_str().unwrap().contains("companion"), "{v}");

    let mut ws = launcher(&h, "m0x6A", &[]).await;
    let r = import_95(&h, "m0x6A").await;
    assert_eq!(r.status(), 202, "{:?}", r.text().await);
    let rubato_protocol::ImportResponse::Rewriting { branch, .. } = r.json().await.unwrap() else {
        panic!("a plan that does not fit is rewritten")
    };
    assert_eq!(branch, "issue/95-hand");
    let cmd = loop {
        let Some(Ok(Message::Text(t))) = ws.next().await else {
            panic!("no launch on the socket")
        };
        let env: ServerEnvelope = serde_json::from_str(&t).unwrap();
        if let ServerMessage::Launch(cmd) = env.message {
            break cmd;
        }
    };
    assert_eq!(cmd.branch, "issue/95-hand");
    assert!(
        cmd.prompt.contains("written outside Rubato"),
        "{}",
        cmd.prompt
    );
    assert!(
        cmd.prompt.contains("nowhere"),
        "the prompt says why: {}",
        cmd.prompt
    );
    let ov = h.overview("m0x6A").await;
    assert!(
        ov.issues
            .iter()
            .find(|i| i.issue.number == 95)
            .unwrap()
            .draft
            .is_none(),
        "no draft until the rewrite mirrors one"
    );
}

/// #122 PR 10 (ADR 0057): the poll tick posts the seam notices, once over two ticks, and the
/// team routes serve the room: what one person posts, another reads.
#[tokio::test]
async fn the_tick_posts_seam_notices_and_the_room_is_read_by_the_team() {
    let h = harness().await;
    for n in [95u64, 96] {
        let branch = format!("issue/{n}-x");
        h.github.with(|g| {
            g.branches
                .get_mut("m0x6A/rubato")
                .unwrap()
                .push((branch.clone(), format!("s{n}")));
            g.files.insert(
                (
                    "m0x6A/rubato".into(),
                    format!("docs/plans/{n}.md"),
                    branch.clone(),
                ),
                PLAN_49.replace("#1", &format!("#{n}")),
            );
        });
        h.pin_issue(n).await;
    }
    tasks::poll_once(&h.app).await.unwrap();
    tasks::poll_once(&h.app).await.unwrap();
    let room = |n: u64, user: &'static str| {
        let h = &h;
        async move {
            let r = h
                .http
                .get(format!(
                    "{}{}?repo=m0x6A%2Frubato&number={n}&branch=issue%2F{n}-x",
                    h.url,
                    rubato_protocol::room::routes::ROOM
                ))
                .header("x-rubato-dev-user", user)
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), 200);
            r.json::<rubato_protocol::RoomView>().await.unwrap()
        }
    };
    let in95 = room(95, "alice").await;
    assert_eq!(in95.messages.len(), 1, "{:?}", in95.messages);
    let notice = in95.messages[0].notice.as_ref().unwrap();
    assert_eq!(
        (
            notice.seam.as_str(),
            notice.other.number,
            notice.other_branch.as_str()
        ),
        ("server-github", 96, "issue/96-x")
    );
    assert_eq!(room(96, "alice").await.messages.len(), 1);

    let r = h
        .http
        .post(format!(
            "{}{}",
            h.url,
            rubato_protocol::room::routes::ROOM_MESSAGES
        ))
        .header("x-rubato-dev-user", "alice")
        .json(&rubato_protocol::RoomPostRequest {
            repo: "m0x6A/rubato".into(),
            number: 95,
            branch: "issue/95-x".into(),
            text: "Shall we share the comments pass?".into(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    let seen = room(95, "bob").await.messages;
    assert_eq!(
        seen.last().map(|m| (m.author.as_str(), m.text.as_str())),
        Some(("alice", "Shall we share the comments pass?"))
    );
}

// ----- issue #82: the merge gate through the overview (plan 82 Decisions 1, 3) ----------------

/// Plan 71 on `branch` at `s71`, an open green pull request #171 from it, the comments given,
/// pinned and polled once; then the view as m0x6A, who has a token.
async fn view_71(
    cutover: Option<chrono::DateTime<chrono::Utc>>,
    branch: &str,
    head_plan: &str,
    comments: Vec<Comment>,
) -> rubato_protocol::pulls::PullDetail {
    let h = harness_with(|c| {
        c.github_app = Some(rubato_server::kernel::config::GitHubApp {
            app_id: 1,
            private_key: "unused".into(),
        });
        c.token_key = Some(rubato_server::kernel::config::TokenKey::from_hex(TOKEN_KEY).unwrap());
        c.comment_approvals_until = cutover;
    })
    .await;
    give_token(&h, "m0x6A", 8 * 3600).await;
    h.github.with(|g| {
        g.branches
            .get_mut("m0x6A/rubato")
            .unwrap()
            .push((branch.into(), "s71".into()));
        g.files.insert(
            (
                "m0x6A/rubato".into(),
                "docs/plans/71.md".into(),
                branch.into(),
            ),
            head_plan.to_owned(),
        );
        let mut pr = open_pull(171, "s71");
        pr.base = Some("main".into());
        g.pulls.insert(("m0x6A/rubato".into(), branch.into()), pr);
        g.checks.insert("s71".into(), ChecksStatus::Green);
        g.check_runs.insert(
            "s71".into(),
            vec![rubato_protocol::pulls::CheckRun {
                name: "ci".into(),
                status: "completed".into(),
                conclusion: Some("success".into()),
                url: "u".into(),
            }],
        );
        g.comments.insert(("m0x6A/rubato".into(), 71), comments);
    });
    h.pin_issue(71).await;
    tasks::poll_once(&h.app).await.unwrap();
    let r = h
        .http
        .get(format!("{}/api/pulls/m0x6A/rubato/171", h.url))
        .header("x-rubato-dev-user", "m0x6A")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    r.json().await.unwrap()
}

fn gate_why(d: &rubato_protocol::pulls::PullDetail) -> Option<String> {
    match &d.merge.plan_gate {
        rubato_protocol::pulls::PlanGate::NotApproved { why } => Some(why.clone()),
        _ => None,
    }
}

#[tokio::test]
async fn the_merge_gate_reads_the_counted_approval_and_the_plan_at_the_head() {
    use rubato_protocol::pulls::plan_why;
    let sha = rubato_server::plans::approval_hash(PLAN_71);
    let approved = |body: String| vec![comment(1, "m0x6A", "OWNER", false, &body)];
    let mut checked = 0;

    // A counted comment approval of the plan at the head opens the gate.
    let d = view_71(
        None,
        "issue/71-plan",
        PLAN_71,
        approved(format!("Approved: plan {sha}")),
    )
    .await;
    assert_eq!(gate_why(&d), None, "{:?}", d.merge);
    assert!(d.merge.can_merge, "{:?}", d.merge);
    checked += 1;

    // The same comment after the cutover does not count: closed (ADR 0054).
    let past = Some(chrono::Utc::now() - chrono::Duration::hours(1));
    let d = view_71(
        past,
        "issue/71-plan",
        PLAN_71,
        approved(format!("Approved: plan {sha}")),
    )
    .await;
    assert_eq!(gate_why(&d).as_deref(), Some(plan_why::NO_APPROVAL));
    assert_eq!(d.merge.why_not.as_deref(), Some("plan_not_approved"));
    checked += 1;

    // No approval at all, with a plan on the branch: closed.
    let d = view_71(None, "issue/71-plan", PLAN_71, vec![]).await;
    assert_eq!(gate_why(&d).as_deref(), Some(plan_why::NO_APPROVAL));
    checked += 1;

    // The plan at the head edited after approval: closed.
    let edited = PLAN_71.replace("| x |", "| changed |");
    let d = view_71(
        None,
        "issue/71-plan",
        &edited,
        approved(format!("Approved: plan {sha}")),
    )
    .await;
    assert_eq!(gate_why(&d).as_deref(), Some(plan_why::CHANGED_AT_HEAD));
    checked += 1;

    // Stacked: approved on a branch that is gone; the head carries the same plan. The overview's
    // version reads NoPlan for that branch, and the gate still opens on the plan at the head.
    let d = view_71(
        None,
        "issue/71-b",
        PLAN_71,
        approved(format!("Approved: plan {sha} on issue/71-a")),
    )
    .await;
    assert_eq!(gate_why(&d), None, "{:?}", d.merge);
    checked += 1;
    println!("checked {checked} merge gate cases through the overview");
}

// ----- issue #82: merge as the person (ADR 0033, design 82 §4) ---------------------------------

/// Pull request #171 from `issue/71-plan` at `s71`, open and green, with no plan anywhere (the
/// gate is `NoPlan`), in a harness that keeps tokens; m0x6A has one.
async fn merging_harness() -> Harness {
    let h = harness_with(|c| {
        c.github_app = Some(rubato_server::kernel::config::GitHubApp {
            app_id: 1,
            private_key: "unused".into(),
        });
        c.token_key = Some(rubato_server::kernel::config::TokenKey::from_hex(TOKEN_KEY).unwrap());
    })
    .await;
    give_token(&h, "m0x6A", 8 * 3600).await;
    h.github.with(|g| {
        g.branches
            .get_mut("m0x6A/rubato")
            .unwrap()
            .push(("issue/71-plan".into(), "s71".into()));
        let mut pr = open_pull(171, "s71");
        pr.base = Some("main".into());
        g.pulls
            .insert(("m0x6A/rubato".into(), "issue/71-plan".into()), pr);
        g.check_runs.insert(
            "s71".into(),
            vec![rubato_protocol::pulls::CheckRun {
                name: "ci".into(),
                status: "completed".into(),
                conclusion: Some("success".into()),
                url: "u".into(),
            }],
        );
    });
    h
}

async fn press_merge(
    h: &Harness,
    head: &str,
    method: &str,
    origin: Option<&str>,
) -> (u16, serde_json::Value) {
    let mut req = h
        .http
        .post(format!("{}{}", h.url, rubato_protocol::pulls::routes::PULLS_MERGE))
        .header("x-rubato-dev-user", "m0x6A")
        .json(&serde_json::json!({"repo": "m0x6A/rubato", "number": 171, "head_sha": head, "method": method}));
    if let Some(o) = origin {
        req = req.header("origin", o);
    }
    let r = req.send().await.unwrap();
    (r.status().as_u16(), r.json().await.unwrap_or_default())
}

fn merges_sent(h: &Harness) -> usize {
    h.github
        .calls()
        .iter()
        .filter(|(k, _)| *k == "merge_as")
        .count()
}

/// Each refusal on its own case, nothing sent for any of them, and the case that merges last so
/// none of them can pass by accident.
#[tokio::test]
async fn merge_is_refused_and_sends_nothing_unless_it_should() {
    use rubato_server::kernel::github::RepoAccess;
    let h = merging_harness().await;
    let mut checked = 0;
    let expect = |(status, body): (u16, serde_json::Value), want: &str| {
        assert_eq!(
            (status, body["reason"].as_str()),
            (409, Some(want)),
            "{body}"
        );
    };
    let set = |f: fn(&mut rubato_server::kernel::github::FakeInner)| h.github.with(f);

    // The head the person saw moved.
    expect(press_merge(&h, "s70", "squash", None).await, "head_changed");
    checked += 1;
    // Draft.
    set(|g| g.pulls.values_mut().for_each(|p| p.draft = true));
    expect(press_merge(&h, "s71", "squash", None).await, "draft");
    set(|g| g.pulls.values_mut().for_each(|p| p.draft = false));
    checked += 1;
    // Checks red, then pending.
    set(|g| g.check_runs.get_mut("s71").unwrap()[0].conclusion = Some("failure".into()));
    expect(
        press_merge(&h, "s71", "squash", None).await,
        "checks_not_green",
    );
    set(|g| {
        let r = &mut g.check_runs.get_mut("s71").unwrap()[0];
        r.status = "in_progress".into();
        r.conclusion = None;
    });
    expect(
        press_merge(&h, "s71", "squash", None).await,
        "checks_not_green",
    );
    set(|g| {
        let r = &mut g.check_runs.get_mut("s71").unwrap()[0];
        r.status = "completed".into();
        r.conclusion = Some("success".into());
    });
    checked += 2;
    // Not mergeable, and fork, through the pull's own read.
    for (fork, mergeable, want) in [
        (false, Some(false), "not_mergeable"),
        (false, None, "not_mergeable"),
        (true, Some(true), "fork"),
    ] {
        h.github.with(|g| {
            let info = g.pulls[&("m0x6A/rubato".to_owned(), "issue/71-plan".to_owned())].clone();
            g.pull_details.insert(
                ("m0x6A/rubato".into(), 171),
                rubato_server::kernel::github::PullFull {
                    info,
                    branch: "issue/71-plan".into(),
                    body: String::new(),
                    fork,
                    mergeable,
                    base_sha: "base-main".into(),
                },
            );
        });
        expect(press_merge(&h, "s71", "squash", None).await, want);
        checked += 1;
    }
    set(|g| g.pull_details.clear());
    // A plan on the branch with no approval.
    set(|g| {
        g.files.insert(
            (
                "m0x6A/rubato".into(),
                "docs/plans/71.md".into(),
                "issue/71-plan".into(),
            ),
            PLAN_71.to_owned(),
        );
    });
    expect(
        press_merge(&h, "s71", "squash", None).await,
        "plan_not_approved",
    );
    set(|g| g.files.retain(|(_, p, _), _| p != "docs/plans/71.md"));
    checked += 1;
    // No push permission; a method the repo does not allow.
    set(|g| {
        g.access.insert(
            ("m0x6A".into(), "m0x6A/rubato".into()),
            RepoAccess {
                push: false,
                triage: false,
                methods: vec![rubato_protocol::MergeMethod::Squash],
            },
        );
    });
    expect(
        press_merge(&h, "s71", "squash", None).await,
        "no_push_permission",
    );
    set(|g| {
        g.access.insert(
            ("m0x6A".into(), "m0x6A/rubato".into()),
            RepoAccess {
                push: true,
                triage: true,
                methods: vec![rubato_protocol::MergeMethod::Merge],
            },
        );
    });
    expect(
        press_merge(&h, "s71", "squash", None).await,
        "method_not_allowed",
    );
    checked += 2;
    // From another site: refused before the handler (ADR 0066).
    let (status, body) = press_merge(&h, "s71", "merge", Some("https://evil.example")).await;
    assert_eq!(
        (status, body["reason"].as_str()),
        (403, Some("cross_origin")),
        "{body}"
    );
    checked += 1;
    assert_eq!(merges_sent(&h), 0, "nothing sent for {checked} refusals");
    // Closed: GitHub reports it closed.
    set(|g| g.pulls.values_mut().for_each(|p| p.open = false));
    expect(press_merge(&h, "s71", "merge", None).await, "not_open");
    set(|g| g.pulls.values_mut().for_each(|p| p.open = true));
    checked += 1;
    // No token for this person.
    let r = h
        .http
        .post(format!("{}{}", h.url, rubato_protocol::pulls::routes::PULLS_MERGE))
        .header("x-rubato-dev-user", "teammate")
        .json(&serde_json::json!({"repo": "m0x6A/rubato", "number": 171, "head_sha": "s71", "method": "merge"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 409);
    let body: serde_json::Value = r.json().await.unwrap();
    assert_eq!(body["reason"], "needs_github_authorization");
    checked += 1;
    assert_eq!(merges_sent(&h), 0);

    // And the case that merges, as the person, at the head, with the method.
    let (status, body) = press_merge(&h, "s71", "merge", None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["state"], "merged");
    let merged = h.github.inner.lock().unwrap().merged.clone();
    assert_eq!(
        merged,
        [(
            "m0x6A".to_owned(),
            "m0x6A/rubato".to_owned(),
            171,
            "s71".to_owned(),
            "merge"
        )]
    );
    // A retry finds the row: merged, not `not_open`, and nothing sent again.
    let (status, body) = press_merge(&h, "s71", "merge", None).await;
    assert_eq!((status, body["state"].as_str()), (200, Some("merged")));
    assert_eq!(merges_sent(&h), 1);
    println!("checked {checked} merge refusals with nothing sent");
}

#[tokio::test]
async fn two_merges_at_once_on_one_head_send_once() {
    let h = merging_harness().await;
    h.github
        .with(|g| g.merge_delay = Some(std::time::Duration::from_millis(300)));
    let (a, b) = tokio::join!(
        press_merge(&h, "s71", "squash", None),
        press_merge(&h, "s71", "squash", None)
    );
    assert_eq!(merges_sent(&h), 1, "{a:?} {b:?}");
    for (status, body) in [a, b] {
        assert!(matches!(status, 200 | 202), "{status} {body}");
    }
}

#[tokio::test]
async fn githubs_refusal_leaves_nothing_behind() {
    let h = merging_harness().await;
    h.github
        .with(|g| g.merge_refused = Some((405, "Base branch was modified".into())));
    let (status, body) = press_merge(&h, "s71", "squash", None).await;
    assert_eq!(
        (status, body["reason"].as_str()),
        (502, Some("github_refused"))
    );
    assert_eq!(body["message"], "Base branch was modified");
    h.github.with(|g| g.merge_refused = None);
    let (status, _) = press_merge(&h, "s71", "squash", None).await;
    assert_eq!(status, 200, "a second press sends again");
    assert_eq!(merges_sent(&h), 2);
}

/// A timeout that merged: opening, then the poll confirms it. A timeout that did not merge:
/// dropped after two complete listings that still show it open, and a second Merge sends once.
/// A truncated listing proves nothing.
#[tokio::test]
async fn a_merge_whose_outcome_is_unknown_is_settled_by_the_poll() {
    let h = merging_harness().await;
    h.github.with(|g| g.merge_times_out = Some(true));
    let (status, body) = press_merge(&h, "s71", "squash", None).await;
    assert_eq!((status, body["state"].as_str()), (202, Some("opening")));
    tasks::poll_once(&h.app).await.unwrap();
    let (status, body) = press_merge(&h, "s71", "squash", None).await;
    assert_eq!(
        (status, body["state"].as_str()),
        (200, Some("merged")),
        "confirmed by the poll"
    );
    assert_eq!(merges_sent(&h), 1);

    let h = merging_harness().await;
    h.github.with(|g| g.merge_times_out = Some(false));
    let (status, _) = press_merge(&h, "s71", "squash", None).await;
    assert_eq!(status, 202);
    // A truncated listing: nothing learnt, however often.
    h.github.with(|g| g.open_pulls_truncated = true);
    for _ in 0..3 {
        tasks::poll_once(&h.app).await.unwrap();
    }
    let (status, _) = press_merge(&h, "s71", "squash", None).await;
    assert_eq!(status, 202, "still opening after truncated listings");
    h.github.with(|g| g.open_pulls_truncated = false);
    tasks::poll_once(&h.app).await.unwrap();
    let (status, _) = press_merge(&h, "s71", "squash", None).await;
    assert_eq!(status, 202, "one complete listing is not enough");
    tasks::poll_once(&h.app).await.unwrap();
    assert_eq!(merges_sent(&h), 1);
    h.github.with(|g| g.merge_times_out = None);
    let (status, body) = press_merge(&h, "s71", "squash", None).await;
    assert_eq!(
        status, 200,
        "dropped after two listings, so Merge sends again: {body}"
    );
    assert_eq!(merges_sent(&h), 2);
}

// ----- ADR 0071: no companion message grants an approval (plan 226 §6) ------------------------

const GUARD_LAUNCH: &str = "9b2e4d1a-3c5f-4e6a-9b7c-8d9e0f1a2b3c";
const GUARD_APPROVAL: &str = "5d3b1f0e-2c4a-4b8e-9f1d-7a6c5e4b3a21";

/// Every column of the two approval tables that grants or describes an approval. The handoff
/// columns a valid `HandoffReport` writes (`handoff_outcome`, `handoff_at`) are left out.
async fn approval_rows(db: &sqlx::SqlitePool) -> Vec<String> {
    use sqlx::Row;
    let mut out = Vec::new();
    for r in sqlx::query("SELECT id, repo, number, branch, draft_id, rev, plan_sha, bundle_hash, approved_by, approved_at, self, summary, created_at FROM rubato_approvals ORDER BY id")
        .fetch_all(db).await.unwrap()
    {
        let cols: Vec<String> = (0..13).map(|i| r.try_get::<String, _>(i).or_else(|_| r.try_get::<i64, _>(i).map(|n| n.to_string())).unwrap_or_default()).collect();
        out.push(format!("rubato_approvals {}", cols.join("|")));
    }
    for r in sqlx::query("SELECT login, repo, number, sha, branch, state FROM plan_approvals ORDER BY login, repo, number, sha")
        .fetch_all(db).await.unwrap()
    {
        let cols: Vec<String> = (0..6).map(|i| r.try_get::<String, _>(i).or_else(|_| r.try_get::<i64, _>(i).map(|n| n.to_string())).unwrap_or_default()).collect();
        out.push(format!("plan_approvals {}", cols.join("|")));
    }
    out
}

/// A pairing, a launch of issue 122 sent to it, and a Rubato approval waiting for its handoff:
/// so a `Launch` result and a `HandoffReport` reach `approve` instead of stopping at a gate.
async fn seed_guard(h: &Harness, companion_id: Uuid) {
    let now = chrono::Utc::now().to_rfc3339();
    sqlx::query("INSERT INTO launches (tenant_id, workspace_id, id, companion_id, user, repo, number, command, created_at) VALUES ('default', 'default', ?, ?, 'm0x6A', 'm0x6A/rubato', 122, '{}', ?)")
        .bind(GUARD_LAUNCH).bind(companion_id.to_string()).bind(&now)
        .execute(&h.app.db).await.unwrap();
    sqlx::query("INSERT INTO rubato_approvals (tenant_id, id, repo, number, branch, draft_id, rev, plan_sha, bundle_hash, approved_by, approved_at, self, summary, created_at) VALUES ('default', ?, 'm0x6A/rubato', 122, 'issue/122-plan-in-rubato', ?, 3, 'abc1234', 'def5678', 'alice', ?, 0, 'ok', ?)")
        .bind(GUARD_APPROVAL).bind(Uuid::from_u128(77).to_string()).bind(&now).bind(&now)
        .execute(&h.app.db).await.unwrap();
}

/// Replay every companion fixture through the websocket as `companion_id`. With `tamper`, a
/// stand-in for a future message kind that writes an approval inserts one after the draft.
/// Returns how many fixtures were replayed and how many the server acked.
async fn replay_every_fixture(
    h: &Harness,
    token: &str,
    companion_id: Uuid,
    tamper: bool,
) -> (usize, usize) {
    let dir = repo_root().join("crates/rubato-protocol/fixtures");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.starts_with("companion_") && n.ends_with(".json"))
        .collect();
    // The Hello first, as a companion sends it; the rest in name order.
    names.sort_by_key(|n| (!n.starts_with("companion_hello"), n.clone()));
    let mut ws = h.connect(token).await;
    let (mut replayed, mut acked) = (0, 0);
    for (i, name) in names.iter().enumerate() {
        let mut env = with_companion(Harness::fixture(name), companion_id);
        env.seq = i as u64 + 1;
        let reply = send(&mut ws, &env).await;
        replayed += 1;
        if matches!(
            reply,
            ServerMessage::Ack { .. } | ServerMessage::Welcome { .. }
        ) {
            acked += 1;
        }
        if tamper && name == "companion_draft.json" {
            sqlx::query("INSERT INTO plan_approvals (tenant_id, login, repo, number, sha, branch, state, created_at) VALUES ('default', 'mallory', 'm0x6A/rubato', 122, 'abc1234', 'issue/122-plan-in-rubato', 'posted', '2026-11-16T00:00:00Z')")
                .execute(&h.app.db).await.unwrap();
        }
    }
    (replayed, acked)
}

#[tokio::test]
async fn no_companion_message_grants_an_approval() {
    let h = harness().await;
    let (companion_id, token) = h.pair("m0x6A").await;
    seed_guard(&h, companion_id).await;
    let before = approval_rows(&h.app.db).await;
    let (replayed, acked) = replay_every_fixture(&h, &token, companion_id, false).await;
    let after = approval_rows(&h.app.db).await;
    println!(
        "replayed {replayed} companion fixtures, {acked} acked; {} approval rows compared",
        before.len()
    );
    assert!(
        replayed >= 12,
        "every fixture, the launch result and the handoff report included"
    );
    assert_eq!(
        before, after,
        "a companion message granted or changed an approval"
    );
    // Did the handoff report reach approve, rather than a gate in front of it?
    use sqlx::Row;
    let outcome: Option<String> =
        sqlx::query("SELECT handoff_outcome FROM rubato_approvals WHERE id = ?")
            .bind(GUARD_APPROVAL)
            .fetch_one(&h.app.db)
            .await
            .unwrap()
            .get("handoff_outcome");
    assert_eq!(
        outcome.as_deref(),
        Some("committed"),
        "the handoff report must reach approve"
    );

    // Must fail on purpose: a message kind that writes an approval is caught.
    let h = harness().await;
    let (companion_id, token) = h.pair("m0x6A").await;
    seed_guard(&h, companion_id).await;
    let before = approval_rows(&h.app.db).await;
    replay_every_fixture(&h, &token, companion_id, true).await;
    assert_ne!(
        before,
        approval_rows(&h.app.db).await,
        "the guard must see a written approval"
    );
}

/// Plan 189 S6: a launch's caps come from the request, the plan, then its workspace's defaults,
/// then the built-in 25 USD and 3 attempts; never from a server-wide setting (ADR 0075).
#[tokio::test]
async fn defaults_come_from_the_workspace() {
    use rubato_server::kernel::workspaces::Registry;
    let h = harness().await;
    let _ws = launcher(&h, "m0x6A", &[]).await;
    pin_3(&h).await;
    let caps = |cap: Option<f64>, limit: Option<u32>| {
        let (mut entries, source) = h.app.workspace_entries();
        entries[0].settings.default_spend_cap_usd = cap;
        entries[0].settings.default_attempt_limit = limit;
        h.app.set_workspaces(Registry { entries, source });
    };
    let launched = || async {
        let r = launch_3(&h, "m0x6A", serde_json::json!({})).await;
        assert_eq!(r.status(), 200);
        let c = r
            .json::<rubato_protocol::LaunchResponse>()
            .await
            .unwrap()
            .command;
        (c.spend_cap_usd, c.attempt_limit)
    };
    caps(Some(5.0), Some(9));
    assert_eq!(launched().await, (5.0, 9), "the workspace's defaults");
    caps(None, None);
    assert_eq!(launched().await, (25.0, 3), "the built-in ones");
    let r = launch_3(&h, "m0x6A", serde_json::json!({ "spend_cap_usd": 2.0 })).await;
    let c = r
        .json::<rubato_protocol::LaunchResponse>()
        .await
        .unwrap()
        .command;
    assert_eq!(c.spend_cap_usd, 2.0, "the request wins");
    println!("checked 3 launches");
}

// ----- the context graph reaches companions (#329, ADR 0086) -------------------------------

mod context_graph_copy {
    use super::*;
    use rubato_graph::Build;
    use rubato_protocol::graph::{GraphNode, id, kind, routes as graph_routes, source_key};
    use rubato_server::context_graph;
    use rubato_server::kernel::config::{ContextGraphConfig, GitHubApp};

    const REPO: &str = "m0x6A/rubato";

    /// A server with the graph on. `as_app` makes it a GitHub App, so a team record is needed.
    async fn server(as_app: bool) -> Harness {
        let h = harness_with(|c| {
            let dir = std::env::temp_dir().join(format!("rubato-graph-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            c.context_graph = Some(ContextGraphConfig {
                regen_secs: 900,
                database_url: format!("sqlite://{}/graph.db?mode=rwc", dir.display()),
            });
            if as_app {
                c.github_app = Some(GitHubApp {
                    app_id: 1,
                    private_key: String::new(),
                });
            }
        })
        .await;
        context_graph::start(&h.app).await.unwrap();
        let store = context_graph::store(&h.app).unwrap();
        let key = source_key::repo(REPO);
        let build = Build {
            source: key.clone(),
            kind: kind::source::REPO.into(),
            head_sha: Some("b35788b".into()),
            map_version: None,
            generator: context_graph::GENERATOR,
            generated_at: chrono::Utc::now(),
            truncated: false,
            nodes: vec![GraphNode {
                id: id::file(REPO, "src/lib.rs"),
                kind: kind::node::FILE.into(),
                name: "lib.rs".into(),
                repo: Some(REPO.into()),
                path: Some("src/lib.rs".into()),
                line: None,
                end_line: None,
                summary: None,
                detail: Default::default(),
            }],
            edges: vec![],
        };
        let g = store.begin_build(&key, &build.kind).await.unwrap();
        store
            .replace_source(Some(g), build, chrono::Utc::now())
            .await
            .unwrap();
        // A source that was never built is not announced and cannot be served.
        store
            .begin_build(&source_key::team("default"), kind::source::TEAM)
            .await
            .unwrap();
        h
    }

    async fn snapshot(h: &Harness, token: Option<&str>, source: &str) -> reqwest::Response {
        let mut req = h.http.get(format!(
            "{}{}?source={source}",
            h.url,
            graph_routes::GRAPH_SNAPSHOT
        ));
        if let Some(t) = token {
            req = req.bearer_auth(t);
        }
        req.send().await.unwrap()
    }

    async fn reason(r: reqwest::Response) -> String {
        r.json::<serde_json::Value>().await.unwrap()["reason"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    #[tokio::test]
    async fn a_pairing_reads_a_source_with_its_token_and_only_while_it_is_not_revoked() {
        // Whose sources a pairing reads is its owner's tenants' (ADR 0087):
        // tests/tenant_paths.rs, where there are two tenants to tell apart.
        let h = server(true).await;
        let (companion_id, token) = h.pair("m0x6A").await;
        let key = source_key::repo(REPO);
        let r = snapshot(&h, Some(&token), &key).await;
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()["content-type"], "application/gzip");
        let body = r.bytes().await.unwrap();
        let snap = rubato_graph::Snapshot::parse(&body, 1 << 20).expect("it hashes to its header");
        assert_eq!(snap.header.head_sha.as_deref(), Some("b35788b"));
        assert_eq!(snap.nodes[0].id, id::file(REPO, "src/lib.rs"));

        // Not a source, and one never built: 404, each with its reason.
        let r = snapshot(&h, Some(&token), "repo/m0x6A/none").await;
        assert_eq!(
            (r.status().as_u16(), reason(r).await.as_str()),
            (404, "unknown_source")
        );
        assert_eq!(
            snapshot(&h, Some(&token), &source_key::team("default"))
                .await
                .status(),
            404
        );
        assert_eq!(snapshot(&h, Some(&token), "").await.status(), 404);

        // Revoked: 401, at once.
        let r = h
            .http
            .delete(format!("{}{}/{}", h.url, pr::PAIRINGS, companion_id))
            .header("x-rubato-dev-user", "m0x6A")
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success(), "{}", r.status());
        assert_eq!(snapshot(&h, Some(&token), &key).await.status(), 401);
        // No token, and a token that is none: 401.
        assert_eq!(snapshot(&h, None, &key).await.status(), 401);
        assert_eq!(snapshot(&h, Some("nope"), &key).await.status(), 401);
    }

    #[tokio::test]
    async fn the_pairing_token_opens_the_snapshot_route_and_nothing_else() {
        let h = server(false).await;
        let (_, token) = h.pair("m0x6A").await;
        // Without the App the server is local, and there is no team to check against.
        assert_eq!(
            snapshot(&h, Some(&token), &source_key::repo(REPO))
                .await
                .status(),
            200
        );
        // The real token is not a web session: no web route takes it.
        let overview = |auth: Option<String>| {
            let mut req =
                reqwest::Client::new().get(format!("{}{}", h.url, overview_routes::OVERVIEW));
            if let Some(a) = auth {
                req = req.header("authorization", a);
            }
            req.send()
        };
        // (The harness runs as a dev user, who needs no credential; what matters is that a
        // bearer adds nothing a route would read. The companion socket still takes it.)
        assert!(
            overview(Some(format!("Bearer {token}")))
                .await
                .unwrap()
                .status()
                .is_success()
        );
        h.connect(&token).await;
        // And a web session's cookie is not a pairing: the snapshot route wants the token.
        let r = h
            .http
            .get(format!(
                "{}{}?source={}",
                h.url,
                graph_routes::GRAPH_SNAPSHOT,
                source_key::repo(REPO)
            ))
            .header("cookie", "rubato_session=anything")
            .header("x-rubato-dev-user", "m0x6A")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 401, "a logged-in person is not a companion");
    }

    #[tokio::test]
    async fn with_the_flag_off_the_route_says_so() {
        let h = harness().await;
        let (_, token) = h.pair("m0x6A").await;
        let r = snapshot(&h, Some(&token), &source_key::repo(REPO)).await;
        assert_eq!(
            (r.status().as_u16(), reason(r).await.as_str()),
            (404, "context_graph_off")
        );
    }

    fn hello(companion_id: Uuid, capabilities: &[&str]) -> CompanionEnvelope {
        CompanionEnvelope {
            seq: 1,
            sent_at: chrono::Utc::now(),
            traceparent: None,
            message: CompanionMessage::Hello {
                companion_id,
                user: "m0x6A".into(),
                companion_version: "t".into(),
                protocol_version: 1,
                last_seen_server_seq: 0,
                capabilities: capabilities.iter().map(|c| (*c).to_owned()).collect(),
                client: Default::default(),
            },
        }
    }

    #[tokio::test]
    async fn a_companion_that_keeps_a_copy_is_told_what_to_hold() {
        let h = server(true).await;
        let (companion_id, token) = h.pair("m0x6A").await;
        let mut ws = h.connect(&token).await;
        let welcome = send(&mut ws, &hello(companion_id, &["context_graph"])).await;
        let ServerMessage::Welcome { capabilities, .. } = welcome else {
            panic!("expected a Welcome, got {welcome:?}");
        };
        assert!(
            capabilities.iter().any(|c| c == "context_graph"),
            "{capabilities:?}"
        );

        assert!(context_graph::announce_to(&h.app, companion_id).await);
        let Some(Ok(Message::Text(t))) = ws.next().await else {
            panic!("no message")
        };
        let env: ServerEnvelope = serde_json::from_str(&t).unwrap();
        let ServerMessage::GraphSources(list) = env.message else {
            panic!("expected GraphSources, got {:?}", env.message);
        };
        // The built source, with what a companion compares; the unbuilt one is not in it.
        assert_eq!(list.sources.len(), 1);
        assert_eq!(list.sources[0].source, source_key::repo(REPO));
        assert_eq!(list.sources[0].head_sha.as_deref(), Some("b35788b"));
        assert!(list.sources[0].content_hash.starts_with("sha256:"));
        assert_eq!(list.check(), Ok(()));
        assert_eq!(context_graph::announce_all(&h.app).await, 1);

        // A companion that keeps no copy is told nothing, whoever owns it.
        let (other, other_token) = h.pair("m0x6A").await;
        let mut ws2 = h.connect(&other_token).await;
        send(&mut ws2, &hello(other, &[])).await;
        assert!(!context_graph::announce_to(&h.app, other).await);
    }

    #[tokio::test]
    async fn a_server_with_the_flag_off_does_not_offer_the_graph() {
        let h = harness().await;
        let (companion_id, token) = h.pair("m0x6A").await;
        let mut ws = h.connect(&token).await;
        let ServerMessage::Welcome { capabilities, .. } =
            send(&mut ws, &hello(companion_id, &["context_graph"])).await
        else {
            panic!("expected a Welcome");
        };
        assert!(!capabilities.iter().any(|c| c == "context_graph"));
        assert!(!context_graph::announce_to(&h.app, companion_id).await);
    }
}

/// A full announce is small: the capped list fits a websocket message many times over, so
/// launches and session messages never wait behind it (ADR 0086). The bytes of a snapshot
/// never ride the socket at all.
#[test]
fn a_full_list_of_graph_sources_is_a_small_message() {
    use rubato_protocol::graph::{GraphSourceInfo, GraphSources};
    let list = |n: usize| GraphSources {
        sources: (0..n)
            .map(|i| GraphSourceInfo {
                source: format!("repo/{}/{}", "o".repeat(39), format!("{i:03}").repeat(33)),
                kind: "repo".into(),
                head_sha: Some("b".repeat(40)),
                map_version: None,
                content_hash: format!("sha256:{}", "a".repeat(64)),
                generated_at: chrono::Utc::now(),
                nodes: 250_000,
                edges: 1_000_000,
                truncated: true,
            })
            .collect(),
    };
    let full = list(rubato_protocol::limits::GRAPH_SOURCES_MAX);
    assert_eq!(full.check(), Ok(()));
    let bytes = serde_json::to_string(&ServerMessage::GraphSources(full))
        .unwrap()
        .len();
    println!(
        "a list of {} sources with the longest names GitHub allows is {bytes} bytes",
        rubato_protocol::limits::GRAPH_SOURCES_MAX
    );
    // 256 sources since tenants (design 345 §6.4): about 105 KiB at the very worst, still one
    // small message beside a websocket's megabytes.
    assert!(bytes < 128 * 1024, "{bytes}");
    // The fixture that makes the cap fail on purpose.
    let over = rubato_protocol::limits::GRAPH_SOURCES_MAX + 1;
    assert_eq!(list(over).check(), Err(over));
}
