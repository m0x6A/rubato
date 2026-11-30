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
