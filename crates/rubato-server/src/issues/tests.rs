//! An issue's view (design 384 §1): its shape, the offer per person, a pull request's number,
//! a repo outside the map, and a GitHub that fails or hangs.

use super::view::{IssuePath, issue_view};
use crate::auth::{CurrentUser, Granted, keep_token};
use crate::kernel::config::{Config, GitHubApp, TokenKey};
use crate::kernel::db::connect;
use crate::kernel::github::{FakeGitHub, IssueFull, RepoAccess};
use crate::kernel::http::Ws;
use crate::kernel::state::{App, AppState, LoadedMap};
use crate::kernel::tenancy::WsKey;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use chrono::{TimeZone, Utc};
use rubato_protocol::issue_change::reason;
use rubato_protocol::{IssueDetail, IssueLabel, IssueState, SystemMap};
use serde_json::Value;
use std::sync::Arc;

pub(super) const REPO: &str = "m0x6A/rubato";

pub(super) struct H {
    pub(super) app: App,
    pub(super) github: Arc<FakeGitHub>,
    _tmp: tempfile::TempDir,
}

pub(super) fn ws() -> WsKey {
    WsKey::of_default(rubato_protocol::DEFAULT_WORKSPACE)
}

pub(super) fn issue(author: &str) -> IssueFull {
    IssueFull {
        title: "Close me".into(),
        body: "## Summary\nA <b>body</b>.".into(),
        state: "open".into(),
        state_reason: None,
        labels: vec![IssueLabel::new("bug", Some("d73a4a"))],
        author: author.into(),
        url: "https://github.com/m0x6A/rubato/issues/7".into(),
        updated_at: Utc.with_ymd_and_hms(2026, 11, 30, 10, 0, 0).unwrap(),
    }
}

/// A server on the fake with Rubato's own map, issue #7 written by `ada`, and two repo labels.
pub(super) async fn harness() -> H {
    let tmp = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}/t.db?mode=rwc", tmp.path().display());
    let pool = connect(&url).await.unwrap();
    let mut cfg = Config::for_tests(url, "m0x6A");
    cfg.github_app = Some(GitHubApp {
        app_id: 1,
        private_key: "unused".into(),
        installation_id: 34,
    });
    cfg.token_key = Some(TokenKey::from_hex(&"07".repeat(32)).unwrap());
    let github = Arc::new(FakeGitHub::new());
    let app = AppState::new(pool, cfg, github.clone());
    let text = include_str!("../../../../docs/design/rubato-map.yml");
    let map: SystemMap = serde_yaml_ng::from_str(text).unwrap();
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
    github.with(|g| {
        g.details.insert((REPO.into(), 7), issue("ada"));
        g.repo_labels.insert(
            REPO.into(),
            vec![
                IssueLabel::new("bug", Some("d73a4a")),
                IssueLabel::new("enhancement", None),
            ],
        );
    });
    H {
        app,
        github,
        _tmp: tmp,
    }
}

pub(super) async fn token(h: &H, login: &str) {
    let kept = keep_token(
        &h.app,
        login,
        &Granted {
            access: format!("tok-{login}"),
            expires_in: Some(chrono::Duration::hours(8)),
            refresh: Some("r".into()),
            refresh_expires_in: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(kept, None);
}

pub(super) fn access(h: &H, login: &str, push: bool, triage: bool) {
    h.github.with(|g| {
        g.access.insert(
            (login.into(), REPO.into()),
            RepoAccess {
                push,
                triage,
                methods: vec![],
            },
        );
    });
}

async fn view(
    h: &H,
    login: &str,
    repo: &str,
    number: u64,
) -> Result<IssueDetail, (StatusCode, Value)> {
    let (owner, name) = repo.split_once('/').unwrap();
    issue_view(
        State(h.app.clone()),
        Ws(ws()),
        CurrentUser(login.into()),
        Path(IssuePath {
            owner: owner.into(),
            repo: name.into(),
            number,
        }),
    )
    .await
    .map(|Json(d)| d)
    .map_err(|(s, Json(v))| (s, v))
}

fn refused(r: Result<IssueDetail, (StatusCode, Value)>) -> (u16, String) {
    let (s, v) = r.expect_err("a refusal");
    (
        s.as_u16(),
        v["reason"].as_str().unwrap_or_default().to_owned(),
    )
}

#[tokio::test]
async fn an_issue_reads_in_full_with_what_the_person_may_do() {
    let h = harness().await;
    token(&h, "bo").await;
    let d = view(&h, "bo", REPO, 7).await.unwrap();
    assert_eq!(
        (d.title.as_str(), d.author.as_str(), d.state),
        ("Close me", "ada", IssueState::Open)
    );
    assert_eq!(d.body, "## Summary\nA <b>body</b>.");
    assert_eq!(d.labels.len(), 1);
    assert_eq!(d.repo_labels.len(), 2);
    assert!(!d.pinned);
    // The fake grants push to whoever has a token.
    assert!(d.offer.can_state && d.offer.can_text && d.offer.can_labels && d.offer.can_comment);
    assert_eq!(d.offer.why_not, None);
    let calls: Vec<_> = h.github.calls().into_iter().map(|c| c.0).collect();
    for want in ["issue_detail", "repo_labels", "repo_as"] {
        assert_eq!(
            calls.iter().filter(|c| **c == want).count(),
            1,
            "{want} in {calls:?}"
        );
    }
}

#[tokio::test]
async fn the_offer_follows_the_token_and_the_permission() {
    let h = harness().await;
    // No token stored: nothing is offered, and nothing is read as the person.
    let d = view(&h, "bo", REPO, 7).await.unwrap();
    assert!(!d.offer.can_state && !d.offer.can_comment);
    assert_eq!(
        d.offer.why_not.as_deref(),
        Some(reason::NEEDS_GITHUB_AUTHORIZATION)
    );
    assert!(!h.github.calls().iter().any(|c| c.0 == "repo_as"));

    // A reader: comment only.
    token(&h, "bo").await;
    access(&h, "bo", false, false);
    let d = view(&h, "bo", REPO, 7).await.unwrap();
    assert!(!d.offer.can_state && !d.offer.can_text && !d.offer.can_labels && d.offer.can_comment);
    assert_eq!(d.offer.why_not.as_deref(), Some(reason::NO_PERMISSION));

    // Triage: state and labels, not the text.
    access(&h, "bo", false, true);
    let d = view(&h, "bo", REPO, 7).await.unwrap();
    assert!(d.offer.can_state && !d.offer.can_text && d.offer.can_labels);

    // The author without push: state and text, not labels.
    token(&h, "Ada").await;
    access(&h, "Ada", false, false);
    let d = view(&h, "Ada", REPO, 7).await.unwrap();
    assert!(d.offer.can_state && d.offer.can_text && !d.offer.can_labels);
}

#[tokio::test]
async fn what_is_not_an_issue_of_the_map_is_refused() {
    let h = harness().await;
    token(&h, "bo").await;
    // No such issue, and a pull request's number (the fake holds no detail for either).
    assert_eq!(
        refused(view(&h, "bo", REPO, 99).await),
        (404, reason::NO_ISSUE.into())
    );
    // A repo the map does not name is never asked for.
    let before = h.github.calls().len();
    assert_eq!(
        refused(view(&h, "bo", "m0x6A/elsewhere", 7).await),
        (404, reason::UNKNOWN_REPO.into())
    );
    assert_eq!(h.github.calls().len(), before);
}

#[tokio::test]
async fn a_failing_or_hanging_github_ends_as_github_failed() {
    let h = harness().await;
    token(&h, "bo").await;
    h.github.with(|g| g.detail_error = Some("boom".into()));
    assert_eq!(
        refused(view(&h, "bo", REPO, 7).await),
        (502, reason::GITHUB_FAILED.into())
    );

    h.github.with(|g| {
        g.detail_error = None;
        g.detail_hangs = true;
    });
    let started = std::time::Instant::now();
    assert_eq!(
        refused(view(&h, "bo", REPO, 7).await),
        (502, reason::GITHUB_FAILED.into())
    );
    assert!(started.elapsed() >= super::read::READ_DEADLINE);
}

#[tokio::test]
async fn a_pinned_issue_says_so() {
    let h = harness().await;
    token(&h, "bo").await;
    let pin = rubato_protocol::IssuePin {
        issue: rubato_protocol::IssueRef::new(REPO.to_owned(), 7),
        target: rubato_protocol::MapRef::node("web"),
        pinned_by: "bo".into(),
        pinned_at: Utc::now(),
    };
    crate::pins::add(&h.app.db, &ws(), &pin).await.unwrap();
    assert!(view(&h, "bo", REPO, 7).await.unwrap().pinned);
}

// ---- Changing an issue as the person (design 384 §3) ----

use super::change::change;
use rubato_protocol::{IssueChange, IssueChangeResponse, IssueRef, StateAsk};

fn seen() -> chrono::DateTime<Utc> {
    issue("ada").updated_at
}

async fn patch(
    h: &H,
    login: &str,
    number: u64,
    req: IssueChange,
) -> Result<IssueChangeResponse, (StatusCode, Value)> {
    change(
        State(h.app.clone()),
        Ws(ws()),
        CurrentUser(login.into()),
        Path(IssuePath::of(REPO, number)),
        Json(req),
    )
    .await
    .map(|Json(r)| r)
    .map_err(|(s, Json(v))| (s, v))
}

fn state(to: StateAsk) -> IssueChange {
    IssueChange {
        base_updated_at: seen(),
        state: Some(to),
        ..Default::default()
    }
}

fn remove() -> IssueChange {
    IssueChange {
        leave_rubato: true,
        ..state(StateAsk::NotPlanned)
    }
}

fn why(r: Result<IssueChangeResponse, (StatusCode, Value)>) -> (u16, String) {
    let (s, v) = r.expect_err("a refusal");
    (
        s.as_u16(),
        v["reason"].as_str().unwrap_or_default().to_owned(),
    )
}

fn updates(h: &H) -> Vec<String> {
    h.github
        .calls()
        .into_iter()
        .filter(|c| c.0 == "update_issue_as")
        .map(|c| c.1)
        .collect()
}

async fn pin(h: &H, workspace: &str, number: u64) {
    let pin = rubato_protocol::IssuePin {
        issue: IssueRef::new(REPO.to_owned(), number),
        target: rubato_protocol::MapRef::node("web"),
        pinned_by: "bo".into(),
        pinned_at: Utc::now(),
    };
    crate::pins::add(&h.app.db, &WsKey::of_default(workspace), &pin)
        .await
        .unwrap();
}

async fn queue(h: &H, companion: uuid::Uuid, login: &str, number: u64, position: i64) {
    sqlx::query("INSERT INTO companion_queue (tenant_id, companion_id, repo, number, position, queued_by, queued_at) VALUES ('default', ?, ?, ?, ?, ?, '2026-11-30T10:00:00Z')")
        .bind(companion.to_string())
        .bind(REPO)
        .bind(number as i64)
        .bind(position)
        .bind(login)
        .execute(&h.app.db)
        .await
        .unwrap();
}

async fn pins_of(h: &H, number: u64) -> usize {
    crate::pins::list_all(&h.app.db)
        .await
        .unwrap()
        .iter()
        .filter(|p| p.issue.number == number)
        .count()
}

/// (login, issue number, position) of every queue entry.
async fn queued(h: &H) -> Vec<(String, u64, u32)> {
    let t = crate::kernel::tenancy::TenantId::default_tenant();
    let mut all: Vec<_> = crate::queue::all(&h.app.db, &t)
        .await
        .unwrap()
        .into_iter()
        .map(|q| (q.queued_by, q.issue.number, q.position))
        .collect();
    all.sort();
    all
}

#[tokio::test]
async fn close_and_reopen_are_sent_as_the_person() {
    let h = harness().await;
    token(&h, "bo").await;
    let r = patch(&h, "bo", 7, state(StateAsk::Completed))
        .await
        .unwrap();
    assert_eq!(r.detail.state, IssueState::Closed);
    assert_eq!(r.detail.state_reason.as_deref(), Some("completed"));
    assert!(!r.still_pinned);
    assert_eq!(
        updates(&h),
        vec![format!(
            r#"bo {REPO}#7 {{"state":"closed","state_reason":"completed"}}"#
        )]
    );

    // A close does not look at updated_at: the base is now a second old.
    let r = patch(&h, "bo", 7, state(StateAsk::Open)).await.unwrap();
    assert_eq!(r.detail.state, IssueState::Open);
    assert_eq!(updates(&h).len(), 2);
    assert!(updates(&h)[1].ends_with(r#"{"state":"open"}"#));
}

#[tokio::test]
async fn a_change_asks_the_poll_to_read_now() {
    let h = harness().await;
    token(&h, "bo").await;
    patch(&h, "bo", 7, state(StateAsk::Completed))
        .await
        .unwrap();
    // The handler stored a permit: the loop's wait ends at once.
    tokio::time::timeout(
        std::time::Duration::from_millis(200),
        h.app.poll_soon.notified(),
    )
    .await
    .expect("the poll was asked to read now");
}

#[tokio::test]
async fn remove_closes_as_not_planned_and_leaves_rubato_for_this_issue_only() {
    let h = harness().await;
    token(&h, "bo").await;
    h.github.with(|g| {
        g.details.insert((REPO.into(), 8), issue("ada"));
    });
    // #7 is pinned in two workspaces and queued by bo and by cy; #8 is pinned and queued too.
    pin(&h, rubato_protocol::DEFAULT_WORKSPACE, 7).await;
    pin(&h, "second", 7).await;
    pin(&h, rubato_protocol::DEFAULT_WORKSPACE, 8).await;
    let (bos, cys) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    queue(&h, bos, "bo", 7, 0).await;
    queue(&h, bos, "bo", 8, 1).await;
    queue(&h, cys, "cy", 7, 0).await;

    let r = patch(&h, "bo", 7, remove()).await.unwrap();
    assert_eq!(r.detail.state_reason.as_deref(), Some("not_planned"));
    assert!(!r.still_pinned && !r.detail.pinned);
    assert!(updates(&h)[0].ends_with(r#"{"state":"closed","state_reason":"not_planned"}"#));
    // Both workspaces' pins of #7 are gone; #8 keeps its pin.
    assert_eq!((pins_of(&h, 7).await, pins_of(&h, 8).await), (0, 1));
    // bo's entry for #7 is gone and the lane closed up; cy's entry is cy's to remove (ADR 0020).
    assert_eq!(
        queued(&h).await,
        vec![("bo".into(), 8, 0), ("cy".into(), 7, 0)]
    );

    // Reopened, it is not pinned again (ADR 0026: no pin comes back by itself).
    patch(&h, "bo", 7, state(StateAsk::Open)).await.unwrap();
    assert_eq!(pins_of(&h, 7).await, 0);
}

#[tokio::test]
async fn a_refused_close_leaves_rubato_as_it_was() {
    let h = harness().await;
    token(&h, "bo").await;
    pin(&h, rubato_protocol::DEFAULT_WORKSPACE, 7).await;
    h.github
        .with(|g| g.update_refused = Some((403, "Resource not accessible by integration".into())));
    let (s, v) = patch(&h, "bo", 7, remove()).await.expect_err("refused");
    assert_eq!(
        (s.as_u16(), v["reason"].as_str()),
        (502, Some(reason::GITHUB_REFUSED))
    );
    assert_eq!(
        (v["status"].as_u64(), v["message"].as_str()),
        (Some(403), Some("Resource not accessible by integration"))
    );
    assert_eq!(pins_of(&h, 7).await, 1);

    // A GitHub that does not answer: said as possibly sent, and the pins stay.
    h.github.with(|g| {
        g.update_refused = None;
        g.update_times_out = Some(true);
    });
    let (s, v) = patch(&h, "bo", 7, remove()).await.expect_err("unknown");
    assert_eq!(
        (s.as_u16(), v["reason"].as_str()),
        (502, Some(reason::GITHUB_FAILED))
    );
    assert!(
        v["message"]
            .as_str()
            .unwrap()
            .contains("may have gone through")
    );
    assert_eq!(pins_of(&h, 7).await, 1);

    // The person looks again and finishes: Remove on the now closed issue takes the pins.
    h.github.with(|g| g.update_times_out = None);
    let r = patch(&h, "bo", 7, remove()).await.unwrap();
    assert!(!r.detail.pinned);
    assert_eq!(pins_of(&h, 7).await, 0);
}

#[tokio::test]
async fn what_the_person_may_not_do_sends_nothing() {
    let h = harness().await;
    // No token.
    assert_eq!(
        why(patch(&h, "bo", 7, state(StateAsk::Completed)).await),
        (409, reason::NEEDS_GITHUB_AUTHORIZATION.into())
    );
    // A reader.
    token(&h, "bo").await;
    access(&h, "bo", false, false);
    assert_eq!(
        why(patch(&h, "bo", 7, state(StateAsk::Completed)).await),
        (409, reason::NO_PERMISSION.into())
    );
    // Triage closes, and may not touch the title.
    access(&h, "bo", false, true);
    let title = IssueChange {
        base_updated_at: seen(),
        title: Some("New".into()),
        ..Default::default()
    };
    assert_eq!(
        why(patch(&h, "bo", 7, title.clone()).await),
        (409, reason::NO_PERMISSION.into())
    );
    // Nor does anyone send an empty change, or one for a repo outside the map, or a missing issue.
    access(&h, "bo", true, true);
    let empty = IssueChange {
        base_updated_at: seen(),
        ..Default::default()
    };
    assert_eq!(
        why(patch(&h, "bo", 7, empty).await),
        (409, reason::INVALID.into())
    );
    assert_eq!(
        why(patch(&h, "bo", 99, state(StateAsk::Completed)).await),
        (404, reason::NO_ISSUE.into())
    );
    assert_eq!(updates(&h), Vec::<String>::new());

    // The author without push closes their own issue.
    token(&h, "ada").await;
    access(&h, "ada", false, false);
    patch(&h, "ada", 7, state(StateAsk::Completed))
        .await
        .unwrap();
    assert_eq!(updates(&h).len(), 1);
    assert!(updates(&h)[0].starts_with("ada "));
}

#[tokio::test]
async fn a_hung_read_before_a_change_ends_as_github_failed_and_sends_nothing() {
    let h = harness().await;
    token(&h, "bo").await;
    h.github.with(|g| g.detail_hangs = true);
    assert_eq!(
        why(patch(&h, "bo", 7, state(StateAsk::Completed)).await),
        (502, reason::GITHUB_FAILED.into())
    );
    assert_eq!(updates(&h), Vec::<String>::new());
}

// ---- Editing title, description and labels (design 384 §2, §3) ----

fn edit() -> IssueChange {
    IssueChange {
        base_updated_at: seen(),
        ..Default::default()
    }
}

#[tokio::test]
async fn title_body_and_labels_reach_github_as_values() {
    let h = harness().await;
    token(&h, "bo").await;
    let r = patch(
        &h,
        "bo",
        7,
        IssueChange {
            title: Some("A better title".into()),
            body: Some(String::new()),
            labels: Some(vec!["enhancement".into()]),
            ..edit()
        },
    )
    .await
    .unwrap();
    assert_eq!(r.detail.title, "A better title");
    assert_eq!(r.detail.body, "");
    assert_eq!(
        r.detail
            .labels
            .iter()
            .map(|l| l.name.as_str())
            .collect::<Vec<_>>(),
        ["enhancement"]
    );
    // The answer carries the new updated_at: the next edit starts from it.
    assert!(r.detail.updated_at > seen());
    assert_eq!(
        updates(&h),
        vec![format!(
            r#"bo {REPO}#7 {{"body":"","labels":["enhancement"],"title":"A better title"}}"#
        )]
    );
    // Only what was asked for is sent: a title alone leaves body and labels out.
    patch(
        &h,
        "bo",
        7,
        IssueChange {
            base_updated_at: r.detail.updated_at,
            title: Some("T2".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(updates(&h)[1].ends_with(r#"{"title":"T2"}"#));
}

#[tokio::test]
async fn an_edit_of_an_issue_that_changed_meanwhile_is_refused_and_sends_nothing() {
    let h = harness().await;
    token(&h, "bo").await;
    // Someone else edits on GitHub after bo read the issue.
    h.github.with(|g| {
        g.details.get_mut(&(REPO.into(), 7)).unwrap().updated_at += chrono::Duration::seconds(30);
    });
    let stale = |c: IssueChange| c;
    for (what, change) in [
        (
            "title",
            stale(IssueChange {
                title: Some("Mine".into()),
                ..edit()
            }),
        ),
        (
            "body",
            stale(IssueChange {
                body: Some("Mine".into()),
                ..edit()
            }),
        ),
        (
            "labels",
            stale(IssueChange {
                labels: Some(vec!["bug".into()]),
                ..edit()
            }),
        ),
    ] {
        assert_eq!(
            why(patch(&h, "bo", 7, change).await),
            (409, reason::CHANGED_SINCE.into()),
            "{what}"
        );
    }
    assert_eq!(updates(&h), Vec::<String>::new());
    // A close on the same stale view goes through: it overwrites nobody's work.
    patch(&h, "bo", 7, state(StateAsk::Completed))
        .await
        .unwrap();
    assert_eq!(updates(&h).len(), 1);
}

#[tokio::test]
async fn an_edit_outside_the_limits_or_the_persons_permission_sends_nothing() {
    use rubato_protocol::issue_change::{BODY_MAX, TITLE_MAX};
    let h = harness().await;
    token(&h, "bo").await;
    let cases = vec![
        (
            "a label the repo lacks",
            IssueChange {
                labels: Some(vec!["nope".into()]),
                ..edit()
            },
            reason::INVALID,
        ),
        (
            "an empty title",
            IssueChange {
                title: Some(" ".into()),
                ..edit()
            },
            reason::INVALID,
        ),
        (
            "a title too long",
            IssueChange {
                title: Some("x".repeat(TITLE_MAX + 1)),
                ..edit()
            },
            reason::INVALID,
        ),
        (
            "a body too long",
            IssueChange {
                body: Some("x".repeat(BODY_MAX + 1)),
                ..edit()
            },
            reason::INVALID,
        ),
    ];
    let n = cases.len();
    for (what, change, want) in cases {
        assert_eq!(
            why(patch(&h, "bo", 7, change).await),
            (409, want.into()),
            "{what}"
        );
    }
    // The author without triage may edit the text and not the labels: GitHub would answer 200
    // and drop them, so Rubato refuses instead (design 384 §2).
    token(&h, "ada").await;
    access(&h, "ada", false, false);
    assert_eq!(
        why(patch(
            &h,
            "ada",
            7,
            IssueChange {
                labels: Some(vec!["bug".into()]),
                ..edit()
            }
        )
        .await),
        (409, reason::NO_PERMISSION.into())
    );
    assert_eq!(updates(&h), Vec::<String>::new());
    patch(
        &h,
        "ada",
        7,
        IssueChange {
            title: Some("Mine to rename".into()),
            ..edit()
        },
    )
    .await
    .unwrap();
    assert_eq!(updates(&h).len(), 1);
    println!("checked {n} invalid edits and the author's two cases");
}

// ---- Commenting as the person, at most once (design 384 §4) ----

use super::comment::comment;
use rubato_protocol::{CommentState, IssueComment, IssueCommentResponse};

const ID: &str = "123e4567-e89b-42d3-a456-426614174000";
const OTHER_ID: &str = "223e4567-e89b-42d3-a456-426614174000";

async fn post(
    h: &H,
    login: &str,
    number: u64,
    id: &str,
    body: &str,
) -> Result<(u16, IssueCommentResponse), (StatusCode, Value)> {
    comment(
        State(h.app.clone()),
        Ws(ws()),
        CurrentUser(login.into()),
        Path(IssuePath::of(REPO, number)),
        Json(IssueComment {
            request_id: id.into(),
            body: body.into(),
        }),
    )
    .await
    .map(|(s, Json(r))| (s.as_u16(), r))
    .map_err(|(s, Json(v))| (s, v))
}

fn comments_sent(h: &H) -> Vec<String> {
    h.github
        .calls()
        .into_iter()
        .filter(|c| c.0 == "comment_as")
        .map(|c| c.1)
        .collect()
}

fn no(r: Result<(u16, IssueCommentResponse), (StatusCode, Value)>) -> (u16, String) {
    let (s, v) = r.expect_err("a refusal");
    (
        s.as_u16(),
        v["reason"].as_str().unwrap_or_default().to_owned(),
    )
}

#[tokio::test]
async fn the_same_request_twice_posts_one_comment() {
    let h = harness().await;
    token(&h, "bo").await;
    let (status, first) = post(&h, "bo", 7, ID, "Looks right to me.").await.unwrap();
    assert_eq!((status, first.state), (200, CommentState::Posted));
    let url = first.url.clone().expect("where the comment is");
    assert!(url.contains("/issues/7#issuecomment-"));
    // A retry, a double click: the first press's answer, and nothing sent.
    let (status, again) = post(&h, "bo", 7, ID, "Looks right to me.").await.unwrap();
    assert_eq!((status, again.url.as_deref()), (200, Some(url.as_str())));
    assert_eq!(
        comments_sent(&h),
        vec![format!("{REPO}#7 Looks right to me.")]
    );
    // Another press is another comment.
    post(&h, "bo", 7, OTHER_ID, "And one more.").await.unwrap();
    assert_eq!(comments_sent(&h).len(), 2);
}

#[tokio::test]
async fn two_requests_at_once_with_one_id_post_once() {
    let h = harness().await;
    token(&h, "bo").await;
    let (a, b) = tokio::join!(post(&h, "bo", 7, ID, "once"), post(&h, "bo", 7, ID, "once"));
    assert!(a.is_ok() && b.is_ok(), "{a:?} {b:?}");
    assert_eq!(comments_sent(&h).len(), 1);
}

#[tokio::test]
async fn an_id_is_not_answered_for_another_issue_or_person() {
    let h = harness().await;
    token(&h, "bo").await;
    token(&h, "cy").await;
    post(&h, "bo", 7, ID, "mine").await.unwrap();
    // The same id for another issue, or from another person: refused, and they learn nothing
    // of bo's comment.
    let (s, v) = post(&h, "bo", 8, ID, "mine")
        .await
        .expect_err("another issue");
    assert_eq!(
        (s.as_u16(), v["reason"].as_str(), v.get("url")),
        (409, Some(reason::INVALID), None)
    );
    assert_eq!(
        no(post(&h, "cy", 7, ID, "theirs").await),
        (409, reason::INVALID.into())
    );
    assert_eq!(comments_sent(&h).len(), 1);
}

#[tokio::test]
async fn a_refused_comment_is_forgotten_and_an_unanswered_one_is_never_sent_again() {
    let h = harness().await;
    token(&h, "bo").await;
    // Refused: nothing was posted, and the same press may be tried again.
    h.github.with(|g| g.comment_refused = Some(403));
    let (s, v) = post(&h, "bo", 7, ID, "hello").await.expect_err("refused");
    assert_eq!(
        (s.as_u16(), v["reason"].as_str(), v["status"].as_u64()),
        (502, Some(reason::GITHUB_REFUSED), Some(403))
    );
    h.github.with(|g| g.comment_refused = None);
    assert_eq!(post(&h, "bo", 7, ID, "hello").await.unwrap().0, 200);

    // No answer: it may be there. Said as opening, and the id is never sent again.
    h.github.with(|g| g.comment_times_out = true);
    let (status, r) = post(&h, "bo", 7, OTHER_ID, "maybe").await.unwrap();
    assert_eq!((status, r.state, r.url), (202, CommentState::Opening, None));
    h.github.with(|g| g.comment_times_out = false);
    let before = comments_sent(&h).len();
    let (status, r) = post(&h, "bo", 7, OTHER_ID, "maybe").await.unwrap();
    assert_eq!((status, r.state), (202, CommentState::Opening));
    assert_eq!(comments_sent(&h).len(), before);
}

#[tokio::test]
async fn a_comment_needs_a_token_and_text_and_old_records_are_pruned() {
    let h = harness().await;
    assert_eq!(
        no(post(&h, "bo", 7, ID, "hello").await),
        (409, reason::NEEDS_GITHUB_AUTHORIZATION.into())
    );
    token(&h, "bo").await;
    assert_eq!(
        no(post(&h, "bo", 7, ID, "  ").await),
        (409, reason::INVALID.into())
    );
    assert_eq!(
        no(post(&h, "bo", 7, "not-an-id", "hello").await),
        (409, reason::INVALID.into())
    );
    assert_eq!(comments_sent(&h), Vec::<String>::new());

    post(&h, "bo", 7, ID, "hello").await.unwrap();
    let now = h.app.clock.now();
    assert_eq!(
        super::store::prune(&h.app.db, now).await.unwrap(),
        0,
        "a fresh record stays"
    );
    let later = now + chrono::Duration::seconds(super::store::KEEP_SECS + 60);
    assert_eq!(super::store::prune(&h.app.db, later).await.unwrap(), 1);
}
