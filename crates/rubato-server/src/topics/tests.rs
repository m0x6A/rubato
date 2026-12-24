//! Topics (ADR 0093, plan 400): who may raise and end what, what an approval stops at, what an
//! agent's question becomes, and what reaches an agent, which is nothing its owner did not pass.

use super::acts::derived;
use super::context::team_context;
use super::handlers::{act, list, raise};
use super::{on_question, open_changes};
use crate::auth::CurrentUser;
use crate::kernel::config::Config;
use crate::kernel::db::{connect, ts};
use crate::kernel::github::FakeGitHub;
use crate::kernel::http::Ws;
use crate::kernel::state::{App, AppState, LoadedMap};
use crate::kernel::telemetry::metric_reader;
use crate::kernel::tenancy::WsKey;
use crate::{plan_drafts, rooms};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use chrono::Utc;
use rubato_protocol::otel::{attr, metric};
use rubato_protocol::topic::{limits, reason};
use rubato_protocol::{
    AgentQuestion, DraftBundle, DraftFile, IssueRef, LaunchCommand, NewTopic, SystemMap, Topic,
    TopicAct, TopicActed, TopicDraft, TopicKind, TopicState, TopicsView, bundle_hash,
};
use uuid::Uuid;

const REPO: &str = "m0x6A/rubato";
const BRANCH: &str = "issue/7-x";

struct H {
    app: App,
    reader: metric_reader::Reader,
    _tmp: tempfile::TempDir,
}

fn ws() -> WsKey {
    WsKey::of_default(rubato_protocol::DEFAULT_WORKSPACE)
}

/// Rubato's own map, with alice on the server and bob on the web.
async fn harness() -> H {
    harness_of(None).await
}

/// As [`harness`], in a team of `members`; with none, every login is a member (ADR 0088).
async fn harness_of(members: Option<&[&str]>) -> H {
    let tmp = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}/t.db?mode=rwc", tmp.path().display());
    let pool = connect(&url).await.unwrap();
    let (reader, metrics) = metric_reader::start();
    let github = std::sync::Arc::new(FakeGitHub::new());
    let mut app = {
        let mut config = Config::for_tests(url, "m0x6A");
        if members.is_some() {
            config.dev_user = None;
        }
        AppState::new(pool, config, github)
    };
    std::sync::Arc::get_mut(&mut app).unwrap().metrics = metrics;
    if let Some(members) = members {
        sqlx::query("INSERT OR IGNORE INTO tenants (id, name, created_by, created_at) VALUES ('default', 'default', 'test', ?)")
            .bind(ts(Utc::now()))
            .execute(&app.db)
            .await
            .unwrap();
        for (n, login) in members.iter().enumerate() {
            sqlx::query("INSERT INTO tenant_members (tenant_id, github_id, login, role, invited_by, invited_at) VALUES ('default', ?, ?, 'member', 'test', ?)")
                .bind(n as i64 + 1)
                .bind(login)
                .bind(ts(Utc::now()))
                .execute(&app.db)
                .await
                .unwrap();
        }
    }
    let text = include_str!("../../../../docs/design/rubato-map.yml");
    let mut map: SystemMap = serde_yaml_ng::from_str(text).unwrap();
    for (node, who) in [("rubato-server", "alice"), ("web", "bob")] {
        map.nodes.iter_mut().find(|n| n.id == node).unwrap().people = vec![who.into()];
    }
    app.set_map(
        &ws(),
        LoadedMap {
            map,
            version: "v".into(),
            loaded_at: Utc::now(),
            yaml: text.into(),
        },
    )
    .await;
    H {
        app,
        reader,
        _tmp: tmp,
    }
}

fn issue() -> IssueRef {
    IssueRef::new(REPO, 7)
}

async fn draft_by(h: &H, owner: &str, body: &str) {
    let path = "docs/plans/7.md".to_owned();
    let text = format!("---\nissue: {REPO}#7\n---\n# Plan\n\n{body}\n");
    plan_drafts::on_draft(
        &h.app,
        &DraftBundle {
            launch_id: Uuid::from_u128(7),
            session_id: None,
            issue: issue(),
            branch: BRANCH.into(),
            bundle_hash: bundle_hash(&path, &[(path.clone(), text.clone())]),
            files: vec![DraftFile { path, text }],
            missing: vec![],
            refused: None,
            at: Utc::now(),
        },
        owner,
    )
    .await;
}

async fn launched(h: &H, user: &str, companion: Uuid) -> Uuid {
    let id = Uuid::new_v4();
    let cmd = LaunchCommand {
        id,
        user: user.into(),
        issue: issue(),
        repo_url: "https://github.com/m0x6A/rubato.git".into(),
        branch: BRANCH.into(),
        base_ref: "origin/main".into(),
        node_ids: vec![],
        spend_cap_usd: 10.0,
        attempt_limit: 3,
        attempt: 1,
        session_id: Uuid::new_v4(),
        prompt: "p".into(),
        otel_resource: Default::default(),
        map_version: None,
        plan_path: None,
        draft: None,
        planning: Default::default(),
        role: Default::default(),
        lead_launch_id: None,
    };
    sqlx::query("INSERT INTO launches (tenant_id, workspace_id, id, companion_id, user, repo, number, command, created_at) VALUES ('default', 'default', ?, ?, ?, ?, 7, ?, ?)")
        .bind(id.to_string())
        .bind(companion.to_string())
        .bind(user)
        .bind(REPO)
        .bind(serde_json::to_string(&cmd).unwrap())
        .bind(ts(Utc::now()))
        .execute(&h.app.db)
        .await
        .unwrap();
    id
}

fn new(kind: TopicKind, text: &str) -> NewTopic {
    NewTopic {
        id: Uuid::new_v4(),
        kind,
        text: text.into(),
        why: None,
        options: vec![],
        issue: None,
        issues: vec![],
        draft: None,
        part: None,
        asked_of: vec![],
    }
}

fn about_draft(kind: TopicKind, text: &str, rev: u32) -> NewTopic {
    NewTopic {
        issue: Some(issue()),
        draft: Some(TopicDraft {
            branch: BRANCH.into(),
            rev,
            section: Some("Tasks".into()),
            quote: Some("one table".into()),
        }),
        ..new(kind, text)
    }
}

type Refusal = (StatusCode, String);

fn why(e: super::handlers::Refused) -> Refusal {
    (e.0, e.1.0["reason"].as_str().unwrap_or("").to_owned())
}

async fn ask(h: &H, who: &str, t: NewTopic) -> Result<Topic, Refusal> {
    raise(
        State(h.app.clone()),
        Ws(ws()),
        CurrentUser(who.into()),
        Json(t),
    )
    .await
    .map(|(_, j)| j.0)
    .map_err(why)
}

async fn doing(h: &H, who: &str, id: Uuid, a: TopicAct) -> Result<TopicActed, Refusal> {
    act(
        State(h.app.clone()),
        Ws(ws()),
        CurrentUser(who.into()),
        Path([("topic_id".to_owned(), id.to_string())].into()),
        Json(a),
    )
    .await
    .map(|j| j.0)
    .map_err(why)
}

async fn seen(h: &H, who: &str) -> TopicsView {
    list(State(h.app.clone()), Ws(ws()), CurrentUser(who.into()))
        .await
        .map_err(why)
        .unwrap()
        .0
}

fn answer(o: &str) -> TopicAct {
    TopicAct::Answer {
        option: Some(o.into()),
        text: None,
    }
}

#[tokio::test]
async fn a_question_goes_to_the_people_of_its_part_and_ends_in_one_answer() {
    let h = harness().await;
    let q = NewTopic {
        issue: Some(issue()),
        part: Some("rubato-server".into()),
        options: vec!["One".into(), " ".into(), "Two".into(), "One".into()],
        ..new(TopicKind::Question, " One table or two? ")
    };
    let t = ask(&h, "carol", q.clone()).await.unwrap();
    assert_eq!(
        (t.text.as_str(), t.options.len()),
        ("One table or two?", 2),
        "trimmed, no empty option, no repeat"
    );
    assert_eq!(t.waits_for, ["alice"], "whom the map names");
    // A retry raises it once.
    assert_eq!(ask(&h, "carol", q.clone()).await.unwrap().id, t.id);
    assert_eq!(seen(&h, "bob").await.topics.len(), 1);
    // Other words, or someone else, with that id are not that topic.
    let other = NewTopic {
        text: "Three tables?".into(),
        ..q.clone()
    };
    assert_eq!(
        ask(&h, "carol", other).await.unwrap_err().1,
        reason::ID_REUSED
    );
    assert_eq!(
        ask(&h, "mallory", q).await.unwrap_err().1,
        reason::ID_REUSED
    );

    assert_eq!(
        doing(&h, "alice", t.id, answer("Three")).await.unwrap_err(),
        (StatusCode::UNPROCESSABLE_ENTITY, reason::NO_ANSWER.into())
    );
    let done = doing(&h, "bob", t.id, answer("Two")).await.unwrap();
    assert_eq!(done.topic.state, TopicState::Settled);
    assert_eq!(done.topic.outcome.unwrap().by, "bob", "says who answered");
    assert!(done.topic.waits_for.is_empty());
    assert_eq!(done.delivered, None, "a person asked: nothing to pass on");
    assert_eq!(
        doing(&h, "alice", t.id, answer("One")).await.unwrap_err(),
        (StatusCode::CONFLICT, reason::CLOSED.into()),
        "the first answer stands"
    );
    assert_eq!(
        done.topic.pass_by.as_deref(),
        Some("carol"),
        "for her agent"
    );
    let raised: u64 = h
        .reader
        .points(metric::TOPICS)
        .iter()
        .filter(|p| p.attrs[attr::TOPIC_ACT] == "raise")
        .map(|p| p.value)
        .sum();
    assert_eq!(raised, 1);
}

#[tokio::test]
async fn a_topic_must_be_about_something_that_exists() {
    let h = harness().await;
    for (t, want) in [
        (new(TopicKind::Question, "x"), reason::NOT_ABOUT_ANYTHING),
        (new(TopicKind::Question, " "), reason::EMPTY),
        (
            NewTopic {
                part: Some("no-such-part".into()),
                ..new(TopicKind::Question, "x")
            },
            reason::UNKNOWN_PART,
        ),
        (
            NewTopic {
                part: Some("rubato-server".into()),
                ..new(TopicKind::Agreement, "x")
            },
            reason::NOT_ABOUT_ANYTHING,
        ),
        (about_draft(TopicKind::Changes, "x", 1), reason::NO_DRAFT),
        (
            new(TopicKind::Goal, &"é".repeat(limits::TEXT_MAX_CHARS + 1)),
            reason::TOO_LONG,
        ),
    ] {
        assert_eq!(ask(&h, "carol", t).await.unwrap_err().1, want);
    }
    draft_by(&h, "alice", "one table").await;
    assert_eq!(
        ask(&h, "carol", about_draft(TopicKind::Changes, "x", 2))
            .await
            .unwrap_err()
            .1,
        reason::NO_DRAFT,
        "no such revision"
    );
    assert!(seen(&h, "carol").await.topics.is_empty(), "nothing stored");
}

#[tokio::test]
async fn changes_wait_for_the_owner_then_for_whoever_asked() {
    let h = harness().await;
    draft_by(&h, "alice", "one table").await;
    let t = ask(&h, "bob", about_draft(TopicKind::Changes, "Use two.", 1))
        .await
        .unwrap();
    assert_eq!(t.waits_for, ["alice"]);
    assert_eq!(t.pass_by.as_deref(), Some("alice"));
    let tenant = ws().tenant().clone();
    let about = issue();
    let open = || open_changes(&h.app, &tenant, &about, BRANCH);
    assert_eq!(
        open().await.unwrap(),
        [(t.id, "bob".to_owned())],
        "an approval stops at it"
    );
    // The owner cannot declare them made; only whoever asked can.
    assert_eq!(
        doing(&h, "alice", t.id, TopicAct::Done { text: None })
            .await
            .unwrap_err(),
        (StatusCode::FORBIDDEN, reason::NOT_YOURS.into())
    );
    // A revision that was under way answers nobody: it is still alice's.
    draft_by(&h, "alice", "one table, tidied").await;
    let now = derived(&h.app, &ws(), t.id).await;
    assert!(!now.to_check);
    assert_eq!(now.waits_for, ["alice"]);
    assert_eq!(now.pass_by.as_deref(), Some("alice"));
    // Passed on, then a newer revision: bob looks again.
    doing(&h, "alice", t.id, TopicAct::PassOn { read: None })
        .await
        .unwrap();
    assert_eq!(derived(&h.app, &ws(), t.id).await.waits_for, ["alice"]);
    draft_by(&h, "alice", "two tables").await;
    assert_eq!(derived(&h.app, &ws(), t.id).await.waits_for, ["bob"]);
    // Not yet: alice's again, with what is missing, and she may send it again.
    let not_yet = TopicAct::NotYet {
        text: Some("The index too.".into()),
    };
    let back = doing(&h, "bob", t.id, not_yet).await.unwrap().topic;
    assert_eq!(back.waits_for, ["alice"]);
    assert_eq!(back.pass_by.as_deref(), Some("alice"));
    assert!(super::acts::message(&back).ends_with("Added: The index too."));
    // She sends it on only as she read it: a page that has not shown the addition is refused.
    assert_eq!(
        doing(&h, "alice", t.id, TopicAct::PassOn { read: None })
            .await
            .unwrap_err(),
        (StatusCode::CONFLICT, reason::REWORDED.into())
    );
    // Or she says herself that they are made.
    let made = doing(&h, "alice", t.id, TopicAct::Made).await.unwrap();
    assert_eq!(made.topic.waits_for, ["bob"]);
    doing(&h, "bob", t.id, TopicAct::Done { text: None })
        .await
        .unwrap();
    assert!(open().await.unwrap().is_empty());
}

#[tokio::test]
async fn an_agreement_is_reached_by_everyone_and_only_on_the_same_words() {
    let h = harness().await;
    let t = ask(
        &h,
        "carol",
        NewTopic {
            part: Some("web-server".into()),
            issues: vec![issue()],
            ..new(TopicKind::Agreement, "Ids are strings.")
        },
    )
    .await
    .unwrap();
    let mut asked = t.waits_for.clone();
    asked.sort();
    assert_eq!(asked, ["alice", "bob"], "both ends of the seam, not carol");
    let agree = |s: &str| TopicAct::Agree { text: s.into() };
    doing(&h, "alice", t.id, agree("Ids are strings."))
        .await
        .unwrap();
    assert_eq!(
        doing(&h, "dave", t.id, agree("Ids are strings."))
            .await
            .unwrap_err()
            .1,
        reason::NOT_YOURS
    );
    doing(
        &h,
        "bob",
        t.id,
        TopicAct::Reword {
            from: "Ids are strings.".into(),
            text: "Ids are UUIDs.".into(),
        },
    )
    .await
    .unwrap();
    // Carol wrote hers over the words she had read: bob's are not lost under it.
    let stale = TopicAct::Reword {
        from: "Ids are strings.".into(),
        text: "Ids are numbers.".into(),
    };
    assert_eq!(
        doing(&h, "carol", t.id, stale).await.unwrap_err().1,
        reason::REWORDED
    );
    assert_eq!(
        doing(&h, "alice", t.id, agree("Ids are strings."))
            .await
            .unwrap_err(),
        (StatusCode::CONFLICT, reason::REWORDED.into()),
        "nobody agrees to words that changed under them"
    );
    doing(&h, "alice", t.id, agree("Ids are UUIDs."))
        .await
        .unwrap();
    let last = doing(&h, "carol", t.id, agree("Ids are UUIDs."))
        .await
        .unwrap();
    assert_eq!(last.topic.state, TopicState::Settled);
    assert_eq!(last.topic.agreed.len(), 3);
}

fn agent_asks(launch: Uuid, part: Option<&str>) -> AgentQuestion {
    AgentQuestion {
        id: Uuid::new_v4(),
        launch_id: launch,
        text: "One table or two?".into(),
        why: None,
        options: vec!["One".into(), "Two".into()],
        part: part.map(str::to_owned),
        at: Utc::now(),
    }
}

#[tokio::test]
async fn an_agents_question_is_its_owners_and_the_answer_waits_for_the_owner() {
    let h = harness().await;
    let companion = Uuid::new_v4();
    let launch = launched(&h, "carol", companion).await;
    // Another machine cannot ask for this launch.
    assert_eq!(
        on_question(&h.app, Uuid::new_v4(), &agent_asks(launch, None))
            .await
            .unwrap(),
        Err("not_this_companion")
    );
    let q = agent_asks(launch, Some("rubato-server"));
    for _ in 0..2 {
        // Replayed after a reconnect: still one topic.
        assert_eq!(
            on_question(&h.app, companion, &q).await.unwrap(),
            Ok(issue())
        );
    }
    let v = seen(&h, "carol").await;
    assert_eq!(v.topics.len(), 1);
    assert_eq!(v.topics[0].launch_id, Some(launch));
    assert_eq!(v.topics[0].waits_for, ["alice"]);

    let a = doing(&h, "alice", q.id, answer("Two")).await.unwrap();
    assert_eq!(a.delivered, None, "alice does not steer carol's agent");
    assert_eq!(a.topic.pass_by.as_deref(), Some("carol"));
    let queued = async || -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM session_messages")
            .fetch_one(&h.app.db)
            .await
            .unwrap()
    };
    assert_eq!(queued().await, 0, "nothing reached the agent");
    assert_eq!(
        doing(&h, "alice", q.id, TopicAct::PassOn { read: None })
            .await
            .unwrap_err(),
        (StatusCode::FORBIDDEN, reason::NOT_YOURS.into())
    );
    let p = doing(&h, "carol", q.id, TopicAct::PassOn { read: None })
        .await
        .unwrap();
    assert_eq!(p.delivered, Some(false), "no session of carol's is live");
    assert!(p.topic.passed_at.is_some());
    assert_eq!(
        doing(&h, "carol", q.id, TopicAct::PassOn { read: None })
            .await
            .unwrap_err()
            .1,
        reason::NOTHING_TO_PASS,
        "passed on once"
    );
}

#[tokio::test]
async fn an_agent_has_a_bounded_number_of_open_questions() {
    let h = harness().await;
    let companion = Uuid::new_v4();
    let launch = launched(&h, "carol", companion).await;
    let mut last = agent_asks(launch, None);
    for _ in 0..limits::OPEN_PER_LAUNCH_MAX {
        last = agent_asks(launch, None);
        let r = on_question(&h.app, companion, &last).await;
        assert!(r.unwrap().is_ok());
    }
    assert_eq!(
        on_question(&h.app, companion, &agent_asks(launch, None))
            .await
            .unwrap(),
        Err(reason::TOO_MANY)
    );
    // A resend of one that was taken is not one too many.
    assert_eq!(
        on_question(&h.app, companion, &last).await.unwrap(),
        Ok(issue())
    );
}

/// The words of everything an agent of `owner`, launched at `since`, may read, sorted.
async fn read_by_agent(h: &H, owner: &str, since: chrono::DateTime<Utc>) -> Vec<String> {
    let c = team_context(&h.app, &ws(), &issue(), owner, since)
        .await
        .unwrap();
    let mut said: Vec<String> = Vec::new();
    said.extend(c.goals.into_iter().map(|g| g.goal));
    said.extend(c.talk.into_iter().map(|t| t.text));
    said.extend(c.answers.into_iter().map(|a| a.answer));
    said.extend(c.changes.into_iter().map(|a| a.text));
    said.extend(c.agreements.into_iter().map(|a| a.text));
    said.sort();
    said
}

/// ADR 0050, ADR 0057: a teammate's words reach carol's agent only when she started it on them,
/// said them or let them through. Every other way they could be about its issue is tried here.
#[tokio::test]
async fn team_context_holds_nothing_the_owner_has_not_let_through() {
    let h = harness().await;
    sqlx::query("INSERT INTO issue_meta (tenant_id, repo, number, github_state, fetched_at) VALUES ('default', ?, 7, 'open', ?)")
        .bind(REPO)
        .bind(ts(Utc::now()))
        .execute(&h.app.db)
        .await
        .unwrap();
    let say = async |who: &str, text: &str| {
        let r = rooms::post(
            State(h.app.clone()),
            CurrentUser(who.into()),
            Json(rubato_protocol::RoomPostRequest {
                repo: REPO.into(),
                number: 7,
                branch: String::new(),
                text: text.into(),
            }),
        )
        .await;
        assert!(r.is_ok());
    };
    let goal = |text: &str, issues: Vec<IssueRef>| NewTopic {
        issues,
        ..new(TopicKind::Goal, text)
    };
    let companion = Uuid::new_v4();
    ask(&h, "bob", goal("goal: before", vec![issue()]))
        .await
        .unwrap();
    let old = ask(&h, "bob", goal("goal: put here later", vec![]))
        .await
        .unwrap();
    say("bob", "talk: before").await;
    draft_by(&h, "carol", "one table").await;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;

    let launch = launched(&h, "carol", companion).await;
    let since = Utc::now();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let started_on = ["goal: before", "talk: before"];
    assert_eq!(read_by_agent(&h, "carol", since).await, started_on);

    // Everything a teammate can say about the issue from here on.
    say("bob", "talk: after").await;
    ask(&h, "bob", goal("goal: after", vec![issue()]))
        .await
        .unwrap();
    let put = TopicAct::SetIssues {
        issues: vec![issue()],
    };
    doing(&h, "bob", old.id, put).await.unwrap();
    let hers = agent_asks(launch, None);
    on_question(&h.app, companion, &hers)
        .await
        .unwrap()
        .unwrap();
    doing(&h, "alice", hers.id, answer("Two")).await.unwrap();
    let in_room = NewTopic {
        issue: Some(issue()),
        ..new(TopicKind::Question, "Which store?")
    };
    let in_room = ask(&h, "carol", in_room).await.unwrap();
    let words = TopicAct::Answer {
        option: None,
        text: Some("answer: to a person".into()),
    };
    doing(&h, "bob", in_room.id, words).await.unwrap();
    let changes = ask(
        &h,
        "bob",
        about_draft(TopicKind::Changes, "changes: two", 1),
    )
    .await
    .unwrap();
    let deal = NewTopic {
        part: Some("web-server".into()),
        issues: vec![issue()],
        asked_of: vec!["alice".into()],
        ..new(TopicKind::Agreement, "agreement: without carol")
    };
    let deal = ask(&h, "bob", deal).await.unwrap();
    let agree = TopicAct::Agree {
        text: "agreement: without carol".into(),
    };
    let reached = doing(&h, "alice", deal.id, agree).await.unwrap();
    assert_eq!(reached.topic.state, TopicState::Settled);
    // Alice has a session on the issue as well, and sends its answer on: hers alone hears it.
    let other = Uuid::new_v4();
    let alices = agent_asks(launched(&h, "alice", other).await, None);
    on_question(&h.app, other, &alices).await.unwrap().unwrap();
    doing(&h, "bob", alices.id, answer("One")).await.unwrap();
    doing(&h, "alice", alices.id, TopicAct::PassOn { read: None })
        .await
        .unwrap();
    assert_eq!(read_by_agent(&h, "carol", since).await, started_on);

    // What carol sends, says or adds herself is there.
    for id in [hers.id, in_room.id, changes.id] {
        let sent = doing(&h, "carol", id, TopicAct::PassOn { read: None })
            .await
            .unwrap();
        assert_eq!(sent.delivered, Some(false), "kept: no live session");
    }
    // Bob adds to his changes after she sent them: not hers to have sent.
    let more = TopicAct::Reply {
        id: Uuid::new_v4(),
        text: "And drop the index.".into(),
    };
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    doing(&h, "bob", changes.id, more).await.unwrap();
    ask(&h, "carol", goal("goal: hers", vec![issue()]))
        .await
        .unwrap();
    assert_eq!(
        read_by_agent(&h, "carol", since).await,
        [
            "Two",
            "answer: to a person",
            "changes: two",
            "goal: before",
            "goal: hers",
            "talk: before"
        ]
    );
    let c = team_context(&h.app, &ws(), &issue(), "carol", since).await;
    assert!(c.unwrap().changes[0].added.is_empty());
}

/// A room is news to whoever takes part in it, until they read it; Rubato's notices never are.
#[tokio::test]
async fn a_room_is_unread_for_those_who_take_part_until_they_read_it() {
    let h = harness().await;
    draft_by(&h, "alice", "one table").await;
    let say = async |who: &str, branch: &str| {
        rooms::post(
            State(h.app.clone()),
            CurrentUser(who.into()),
            Json(rubato_protocol::RoomPostRequest {
                repo: REPO.into(),
                number: 7,
                branch: branch.into(),
                text: "Hello.".into(),
            }),
        )
        .await
        .map(|_| ())
        .map_err(|(s, _)| s)
    };
    assert_eq!(
        say("bob", "").await,
        Err(StatusCode::NOT_FOUND),
        "Rubato does not know the issue"
    );
    say("bob", BRANCH).await.unwrap();
    say("bob", BRANCH).await.unwrap();
    let u = seen(&h, "alice").await.unread;
    assert_eq!((u.len(), u[0].count), (1, 2), "the draft is alice's");
    assert!(seen(&h, "bob").await.unread.is_empty(), "bob's own words");
    assert!(seen(&h, "carol").await.unread.is_empty(), "takes no part");
    rooms::read(
        State(h.app.clone()),
        CurrentUser("alice".into()),
        Json(rubato_protocol::RoomKey {
            repo: REPO.into(),
            number: 7,
            branch: BRANCH.into(),
        }),
    )
    .await;
    assert!(seen(&h, "alice").await.unread.is_empty());

    // The issue's own room opens with the issue, before any plan.
    sqlx::query("INSERT INTO issue_meta (tenant_id, repo, number, github_state, fetched_at) VALUES ('default', ?, 7, 'open', ?)")
        .bind(REPO)
        .bind(ts(Utc::now()))
        .execute(&h.app.db)
        .await
        .unwrap();
    say("bob", "").await.unwrap();
}

/// A person hears that their question was answered, once, also when it is an old one.
#[tokio::test]
async fn an_answer_comes_back_to_whoever_asked_until_they_have_seen_it() {
    let h = harness().await;
    let start = Utc::now();
    h.app.clock.set(start);
    let q = NewTopic {
        part: Some("rubato-server".into()),
        options: vec!["One".into(), "Two".into()],
        ..new(TopicKind::Question, "One table or two?")
    };
    let id = ask(&h, "carol", q).await.unwrap().id;
    // Longer ago than settled topics are listed.
    h.app.clock.set(start + chrono::Duration::days(120));
    doing(&h, "alice", id, answer("Two")).await.unwrap();
    let v = seen(&h, "carol").await;
    assert_eq!(v.topics.len(), 1, "as new as its answer");
    let news = v.topics[0].news_at.expect("news to carol");
    assert_eq!(
        doing(&h, "alice", id, TopicAct::Seen { up_to: news })
            .await
            .unwrap_err()
            .1,
        reason::NOT_YOURS
    );
    // A reply after what she was shown is still news.
    h.app.clock.set(start + chrono::Duration::days(121));
    let reply = TopicAct::Reply {
        id: Uuid::new_v4(),
        text: "Or one, with a kind.".into(),
    };
    doing(&h, "bob", id, reply).await.unwrap();
    let after = doing(&h, "carol", id, TopicAct::Seen { up_to: news }).await;
    assert!(after.unwrap().topic.news_at.is_some_and(|at| at > news));
    let up_to = seen(&h, "carol").await.topics[0].news_at.unwrap();
    let after = doing(&h, "carol", id, TopicAct::Seen { up_to }).await;
    assert_eq!(after.unwrap().topic.news_at, None);
}

/// Only members are asked, and one who leaves holds nothing up: an agreement the rest hold to is
/// reached, and a question goes back to whoever asked.
#[tokio::test]
async fn a_person_outside_the_team_is_not_asked_and_one_who_left_is_not_waited_for() {
    let h = harness_of(Some(&["alice", "bob", "carol"])).await;
    let to = |kind, who: &str| NewTopic {
        part: Some("web-server".into()),
        asked_of: vec![who.into()],
        ..new(kind, "The server owns the schema.")
    };
    assert_eq!(
        ask(&h, "alice", to(TopicKind::Question, "mallory"))
            .await
            .unwrap_err(),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            reason::NOT_A_MEMBER.into()
        )
    );
    let q = ask(&h, "alice", to(TopicKind::Question, "carol")).await;
    let q = q.unwrap();
    assert_eq!(q.waits_for, ["carol"]);
    let both = NewTopic {
        asked_of: vec!["bob".into(), "carol".into()],
        ..to(TopicKind::Agreement, "bob")
    };
    let a = ask(&h, "alice", both).await.unwrap();
    let text = a.text.clone();
    doing(&h, "bob", a.id, TopicAct::Agree { text })
        .await
        .unwrap();
    assert_eq!(derived(&h.app, &ws(), a.id).await.waits_for, ["carol"]);

    let mut tx = h.app.db.begin().await.unwrap();
    sqlx::query("DELETE FROM tenant_members WHERE login = 'carol'")
        .execute(&mut *tx)
        .await
        .unwrap();
    let left = ["alice".to_owned(), "bob".to_owned()];
    let n = super::leave_person(&mut tx, ws().tenant(), &left, Utc::now()).await;
    assert_eq!(n.unwrap(), 1);
    tx.commit().await.unwrap();
    let a = derived(&h.app, &ws(), a.id).await;
    assert_eq!(a.state, TopicState::Settled);
    assert_eq!(a.outcome.unwrap().by, "bob", "who agreed last");
    assert_eq!(derived(&h.app, &ws(), q.id).await.waits_for, ["alice"]);
}

/// `AgentQuestionWaiting` fires on this gauge: an open question of an agent that is there counts,
/// one whose session has ended does not.
#[tokio::test]
async fn the_gauge_says_how_long_a_live_agents_question_has_waited() {
    let h = harness().await;
    let companion = Uuid::new_v4();
    let launch = launched(&h, "carol", companion).await;
    let start = Utc::now();
    h.app.clock.set(start);
    let q = agent_asks(launch, None);
    on_question(&h.app, companion, &q).await.unwrap().unwrap();
    h.app.clock.set(start + chrono::Duration::hours(5));
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    h.app.companions.lock().unwrap().insert(
        companion,
        crate::kernel::state::CompanionConn::new(tx, Utc::now()),
    );
    let waited = async |status: &str| -> u64 {
        let s = serde_json::json!({
            "session_id": "s", "companion_id": companion, "user": "carol", "cwd": "/w",
            "status": status, "source": "hook", "last_seen": Utc::now(), "launch_id": launch,
        });
        h.app
            .set_sessions(companion, vec![serde_json::from_value(s).unwrap()]);
        super::record_gauges(&h.app).await.unwrap();
        h.reader
            .points(metric::TOPICS_OLDEST_AGENT_QUESTION)
            .last()
            .unwrap()
            .value
    };
    assert_eq!(waited("idle").await, 5 * 3600);
    assert_eq!(waited("ended").await, 0, "nobody is held up");
}

/// Every entry of Needs you can be cleared: a room of an earlier branch has no view of its own, so
/// reading the issue's room reads it too, and nobody is asked to call an agent that has ended.
#[tokio::test]
async fn nothing_waits_that_nobody_can_open() {
    let h = harness().await;
    for (id, who, at) in [("m1", "alice", 2), ("m2", "bob", 1)] {
        sqlx::query("INSERT INTO room_messages (tenant_id, id, repo, number, branch, author_kind, author, text, at) VALUES ('default', ?, ?, 7, 'issue/7-old', 'person', ?, 'Hello.', ?)")
            .bind(id)
            .bind(REPO)
            .bind(who)
            .bind(ts(Utc::now() - chrono::Duration::hours(at)))
            .execute(&h.app.db)
            .await
            .unwrap();
    }
    assert_eq!(seen(&h, "alice").await.unread.len(), 1);
    rooms::read(
        State(h.app.clone()),
        CurrentUser("alice".into()),
        Json(rubato_protocol::RoomKey {
            repo: REPO.into(),
            number: 7,
            branch: BRANCH.into(),
        }),
    )
    .await;
    assert!(seen(&h, "alice").await.unread.is_empty());

    let (companion, launch) = (Uuid::new_v4(), Uuid::new_v4());
    sqlx::query("INSERT INTO room_requests (tenant_id, id, repo, number, branch, owner, launch_id, requested_by, at, state) VALUES ('default', ?, ?, 7, ?, 'alice', ?, 'bob', ?, 'pending')")
        .bind(Uuid::new_v4().to_string())
        .bind(REPO)
        .bind(BRANCH)
        .bind(launch.to_string())
        .bind(ts(Utc::now()))
        .execute(&h.app.db)
        .await
        .unwrap();
    for (status, calls) in [("idle", 1), ("ended", 0)] {
        let s = serde_json::json!({
            "session_id": "s", "companion_id": companion, "user": "alice", "cwd": "/w",
            "status": status, "source": "hook", "last_seen": Utc::now(), "launch_id": launch,
        });
        h.app
            .set_sessions(companion, vec![serde_json::from_value(s).unwrap()]);
        assert_eq!(seen(&h, "alice").await.calls.len(), calls, "{status}");
    }
}

/// A text too long for one message says that it was cut, and what is missing now comes first.
#[test]
fn a_long_request_for_changes_says_it_was_cut_and_keeps_the_newest_words() {
    let topic: Topic = serde_json::from_value(serde_json::json!({
        "id": Uuid::nil(), "kind": "changes", "text": "Use two tables.", "why": "w".repeat(4000),
        "asked_by": "bob", "at": Utc::now(), "state": "open",
        "replies": [
            {"id": Uuid::nil(), "author": "bob", "text": "o".repeat(3900), "at": Utc::now()},
            {"id": Uuid::nil(), "author": "bob", "text": "The index is still missing.", "at": Utc::now()},
        ],
    }))
    .unwrap();
    let m = super::acts::bounded_message(&topic, 8000);
    assert_eq!(m.chars().count(), 8000);
    assert!(m.contains("The index is still missing."));
    assert!(m.ends_with("call team_context for all of it.)"));
    let whole = super::acts::bounded_message(&topic, 9000);
    assert!(!whole.contains("Cut here"));
}
