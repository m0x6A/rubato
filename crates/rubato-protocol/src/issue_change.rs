//! An issue read in full and changed from Rubato, as the person (issue #384, ADR 0092): its
//! view, read on demand and never stored, and the rule that says what the person may do to it,
//! [`change_refusal`], pure, used by the view's offer and by every write alike. Facts GitHub
//! reported; nothing here is a progress state.

use crate::ids::IssueRef;
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A title is at most this many characters.
pub const TITLE_MAX: usize = 256;
/// A body, and a comment, is at most this many characters (GitHub's own limit).
pub const BODY_MAX: usize = 65_536;
/// An issue carries at most this many labels from Rubato.
pub const LABELS_MAX: usize = 20;
/// A repository's labels are read as one page of this many.
pub const REPO_LABELS_PER_PAGE: usize = 100;

/// Open or closed, as GitHub says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IssueState {
    Open,
    Closed,
}

/// A label: its name, and its colour when GitHub gave six hex digits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct IssueLabel {
    pub name: String,
    /// Six hex digits, no `#`. Absent when GitHub's value was anything else: it is put into a
    /// style, so nothing but a colour may pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

impl IssueLabel {
    /// `color` is kept only when it is six hex digits.
    pub fn new(name: impl Into<String>, color: Option<&str>) -> Self {
        Self {
            name: name.into(),
            color: color
                .filter(|c| c.len() == 6 && c.bytes().all(|b| b.is_ascii_hexdigit()))
                .map(str::to_ascii_lowercase),
        }
    }
}

/// What the person may do to the issue from Rubato, per kind of change, so the page turns off
/// only what would be refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ChangeOffer {
    /// Close, reopen, remove.
    pub can_state: bool,
    /// Title and description.
    pub can_text: bool,
    pub can_labels: bool,
    pub can_comment: bool,
    /// A [`reason`] for what is off: the first that applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why_not: Option<String>,
}

impl ChangeOffer {
    pub fn new(issue: &IssueFacts<'_>, person: Option<&IssuePerson>) -> Self {
        let no = |k| may(k, issue, person);
        let all = [
            no(ChangeKind::State),
            no(ChangeKind::Text),
            no(ChangeKind::Labels),
            no(ChangeKind::Comment),
        ];
        Self {
            can_state: all[0].is_none(),
            can_text: all[1].is_none(),
            can_labels: all[2].is_none(),
            can_comment: all[3].is_none(),
            why_not: all.into_iter().flatten().next().map(str::to_owned),
        }
    }
}

/// An issue's view (`GET /api/issues/{owner}/{repo}/{number}`, ADR 0092): read from GitHub when
/// opened, not stored. Title, body and label names are untrusted text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct IssueDetail {
    pub issue: IssueRef,
    pub title: String,
    /// The description, as written: Markdown, shown under ADR 0079's rules.
    #[serde(default)]
    pub body: String,
    pub state: IssueState,
    /// GitHub's `state_reason` (`completed`, `not_planned`, `reopened`, …), when it gave one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_reason: Option<String>,
    #[serde(default)]
    pub labels: Vec<IssueLabel>,
    /// GitHub login of who wrote it; the App's own login for an issue created in Rubato.
    pub author: String,
    pub url: String,
    /// When GitHub last saw it change. An edit carries it back as `base_updated_at`.
    pub updated_at: DateTime<Utc>,
    /// The labels the repository has, for the edit form: one page of
    /// [`REPO_LABELS_PER_PAGE`].
    #[serde(default)]
    pub repo_labels: Vec<IssueLabel>,
    pub offer: ChangeOffer,
    /// When GitHub was read for this view.
    pub read_at: DateTime<Utc>,
    /// Pins of the issue remain in Rubato although it is closed: *Remove* can still finish.
    #[serde(default)]
    pub pinned: bool,
}

/// The state a change asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StateAsk {
    Open,
    /// Closed as done.
    Completed,
    /// Closed as not planned: what *Remove* sends.
    NotPlanned,
}

/// Change an issue as yourself (`PATCH /api/issues/{owner}/{repo}/{number}`, ADR 0092). Every
/// field names a value, not a delta, so the same request sent twice ends in the same issue.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct IssueChange {
    /// The `updated_at` of the view the person acted on. Checked when title, body or labels
    /// change.
    pub base_updated_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// The whole set of labels the issue is to have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<StateAsk>,
    /// *Remove*: with `state` `not_planned`, also delete the issue's pins in the tenant and its
    /// entries in the person's own queues.
    #[serde(default)]
    pub leave_rubato: bool,
}

/// The answer to an [`IssueChange`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct IssueChangeResponse {
    /// The issue as GitHub answered it.
    pub detail: IssueDetail,
    /// *Remove* closed the issue and could not delete its pins or queue entries: it is closed
    /// and still pinned.
    #[serde(default)]
    pub still_pinned: bool,
}

/// Comment on an issue as yourself (`POST /api/issues/{owner}/{repo}/{number}/comments`,
/// ADR 0092): posted at most once per `request_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct IssueComment {
    /// A v4 uuid the page makes once per press.
    pub request_id: String,
    pub body: String,
}

/// Where a comment is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CommentState {
    Posted,
    /// Sent, and GitHub did not answer: it may be there. Never sent again.
    Opening,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct IssueCommentResponse {
    pub state: CommentState,
    /// The comment on GitHub, once posted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// What GitHub says about the issue, read fresh, for [`change_refusal`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IssueFacts<'a> {
    pub author: &'a str,
    pub updated_at: DateTime<Utc>,
    /// Names of the labels the repository has.
    pub repo_labels: &'a [String],
}

/// What GitHub says about the person on the repo, read with their token. Absent when no token
/// is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuePerson {
    pub login: String,
    pub push: bool,
    pub triage: bool,
}

/// The kinds of change, each with its own permission (design 384 §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    State,
    Text,
    Labels,
    Comment,
}

/// Why the person may not make a change of `kind`, after GitHub's own rules; `None` when they
/// may. Labels are checked here because GitHub does not refuse them: it answers 200 and drops
/// them.
pub fn may(
    kind: ChangeKind,
    issue: &IssueFacts<'_>,
    person: Option<&IssuePerson>,
) -> Option<&'static str> {
    let Some(p) = person else {
        return Some(reason::NEEDS_GITHUB_AUTHORIZATION);
    };
    let author = !issue.author.is_empty() && issue.author.eq_ignore_ascii_case(&p.login);
    let ok = match kind {
        ChangeKind::State => p.push || p.triage || author,
        ChangeKind::Text => p.push || author,
        ChangeKind::Labels => p.push || p.triage,
        ChangeKind::Comment => true,
    };
    (!ok).then_some(reason::NO_PERMISSION)
}

fn too_long(s: &str, max: usize) -> bool {
    s.chars().count() > max
}

/// What is wrong with the change itself, whoever asks.
fn invalid(issue: &IssueFacts<'_>, ask: &IssueChange) -> bool {
    let nothing =
        ask.title.is_none() && ask.body.is_none() && ask.labels.is_none() && ask.state.is_none();
    nothing
        || (ask.leave_rubato && ask.state != Some(StateAsk::NotPlanned))
        || ask
            .title
            .as_deref()
            .is_some_and(|t| t.trim().is_empty() || too_long(t, TITLE_MAX))
        || ask.body.as_deref().is_some_and(|b| too_long(b, BODY_MAX))
        || ask.labels.as_deref().is_some_and(|l| {
            l.len() > LABELS_MAX || l.iter().any(|n| !issue.repo_labels.contains(n))
        })
}

/// Why Rubato will not send the change, first match wins (ADR 0092, design 384 §2); `None`
/// when it may.
pub fn change_refusal(
    issue: &IssueFacts<'_>,
    person: Option<&IssuePerson>,
    ask: &IssueChange,
) -> Option<&'static str> {
    let kinds = [
        (ask.state.is_some(), ChangeKind::State),
        (ask.title.is_some() || ask.body.is_some(), ChangeKind::Text),
        (ask.labels.is_some(), ChangeKind::Labels),
    ];
    if person.is_none() {
        return Some(reason::NEEDS_GITHUB_AUTHORIZATION);
    }
    for (asked, kind) in kinds {
        if asked && let Some(why) = may(kind, issue, person) {
            return Some(why);
        }
    }
    if invalid(issue, ask) {
        return Some(reason::INVALID);
    }
    let overwrites = ask.title.is_some() || ask.body.is_some() || ask.labels.is_some();
    if overwrites && ask.base_updated_at != issue.updated_at {
        return Some(reason::CHANGED_SINCE);
    }
    None
}

/// Why Rubato will not post the comment; `None` when it may.
pub fn comment_refusal(person: Option<&IssuePerson>, ask: &IssueComment) -> Option<&'static str> {
    if person.is_none() {
        return Some(reason::NEEDS_GITHUB_AUTHORIZATION);
    }
    let id_ok = ask.request_id.len() == 36
        && ask
            .request_id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || b == b'-');
    if !id_ok || ask.body.trim().is_empty() || too_long(&ask.body, BODY_MAX) {
        return Some(reason::INVALID);
    }
    None
}

/// Why Rubato will not change an issue or comment on it: the `reason` of a refusal,
/// `ChangeOffer.why_not` and `rubato.reason` on `rubato.web.rejected`.
pub mod reason {
    pub const NEEDS_GITHUB_AUTHORIZATION: &str = "needs_github_authorization";
    /// The person's permission on the repo does not cover the change, and they did not write
    /// the issue.
    pub const NO_PERMISSION: &str = "no_permission";
    /// An empty change, a title, body or comment outside the limits, a label the repo lacks.
    pub const INVALID: &str = "invalid";
    /// Title, body or labels were to change and the issue is not as the person saw it.
    pub const CHANGED_SINCE: &str = "changed_since";
    /// GitHub refused; its status and message are in the answer.
    pub const GITHUB_REFUSED: &str = "github_refused";
    /// A read failed or timed out, or a write did not answer: it may have gone through.
    pub const GITHUB_FAILED: &str = "github_failed";
    /// The repo is not one the workspace's map names and the installation covers.
    pub const UNKNOWN_REPO: &str = "unknown_repo";
    /// GitHub has no such issue, or the number is a pull request.
    pub const NO_ISSUE: &str = "no_issue";
    /// Every reason [`super::change_refusal`] returns, in its order.
    pub const ORDER: [&str; 4] = [
        NEEDS_GITHUB_AUTHORIZATION,
        NO_PERMISSION,
        INVALID,
        CHANGED_SINCE,
    ];
}

/// Map-scoped (ADR 0089).
pub mod routes {
    /// `GET`: an [`super::IssueDetail`]. `PATCH` an [`super::IssueChange`].
    pub const ISSUE: &str = "/api/issues/{owner}/{repo}/{number}";
    /// `POST` an [`super::IssueComment`].
    pub const ISSUE_COMMENTS: &str = "/api/issues/{owner}/{repo}/{number}/comments";
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    fn person(login: &str, push: bool, triage: bool) -> IssuePerson {
        IssuePerson {
            login: login.into(),
            push,
            triage,
        }
    }

    const SEEN: &str = "2026-11-30T10:00:00Z";

    fn ask() -> IssueChange {
        IssueChange {
            base_updated_at: at(SEEN),
            ..Default::default()
        }
    }

    /// A row's name, who asks, what for, when the issue last changed, the refusal expected.
    type Row = (
        &'static str,
        Option<IssuePerson>,
        IssueChange,
        &'static str,
        Option<&'static str>,
    );

    /// Every row: who asks, what for, when the issue last changed, and the refusal expected.
    fn rows() -> Vec<Row> {
        let close = IssueChange {
            state: Some(StateAsk::Completed),
            ..ask()
        };
        let title = IssueChange {
            title: Some("New".into()),
            ..ask()
        };
        let labels = |l: &[&str]| IssueChange {
            labels: Some(l.iter().map(|s| s.to_string()).collect()),
            ..ask()
        };
        let later = "2026-11-30T10:00:05Z";
        vec![
            (
                "no token",
                None,
                close.clone(),
                SEEN,
                Some(reason::NEEDS_GITHUB_AUTHORIZATION),
            ),
            (
                "push closes",
                Some(person("bo", true, false)),
                close.clone(),
                SEEN,
                None,
            ),
            (
                "triage closes",
                Some(person("bo", false, true)),
                close.clone(),
                SEEN,
                None,
            ),
            (
                "the author closes, whatever the case",
                Some(person("ADA", false, false)),
                close.clone(),
                SEEN,
                None,
            ),
            (
                "a reader does not close",
                Some(person("bo", false, false)),
                close.clone(),
                SEEN,
                Some(reason::NO_PERMISSION),
            ),
            (
                "a close ignores updated_at",
                Some(person("bo", true, false)),
                close.clone(),
                later,
                None,
            ),
            (
                "push edits",
                Some(person("bo", true, false)),
                title.clone(),
                SEEN,
                None,
            ),
            (
                "the author edits",
                Some(person("ada", false, false)),
                title.clone(),
                SEEN,
                None,
            ),
            (
                "triage does not edit text",
                Some(person("bo", false, true)),
                title.clone(),
                SEEN,
                Some(reason::NO_PERMISSION),
            ),
            (
                "triage labels",
                Some(person("bo", false, true)),
                labels(&["bug"]),
                SEEN,
                None,
            ),
            (
                "the author does not label",
                Some(person("ada", false, false)),
                labels(&["bug"]),
                SEEN,
                Some(reason::NO_PERMISSION),
            ),
            (
                "a label the repo lacks",
                Some(person("bo", true, false)),
                labels(&["nope"]),
                SEEN,
                Some(reason::INVALID),
            ),
            (
                "no labels at all is a change",
                Some(person("bo", true, false)),
                labels(&[]),
                SEEN,
                None,
            ),
            (
                "an empty change",
                Some(person("bo", true, false)),
                ask(),
                SEEN,
                Some(reason::INVALID),
            ),
            (
                "an empty title",
                Some(person("bo", true, false)),
                IssueChange {
                    title: Some("  ".into()),
                    ..ask()
                },
                SEEN,
                Some(reason::INVALID),
            ),
            (
                "a title too long",
                Some(person("bo", true, false)),
                IssueChange {
                    title: Some("x".repeat(TITLE_MAX + 1)),
                    ..ask()
                },
                SEEN,
                Some(reason::INVALID),
            ),
            (
                "a body too long",
                Some(person("bo", true, false)),
                IssueChange {
                    body: Some("x".repeat(BODY_MAX + 1)),
                    ..ask()
                },
                SEEN,
                Some(reason::INVALID),
            ),
            (
                "leave_rubato without not_planned",
                Some(person("bo", true, false)),
                IssueChange {
                    leave_rubato: true,
                    ..close.clone()
                },
                SEEN,
                Some(reason::INVALID),
            ),
            (
                "remove",
                Some(person("bo", true, false)),
                IssueChange {
                    leave_rubato: true,
                    state: Some(StateAsk::NotPlanned),
                    ..ask()
                },
                SEEN,
                None,
            ),
            (
                "text changed since",
                Some(person("bo", true, false)),
                title.clone(),
                later,
                Some(reason::CHANGED_SINCE),
            ),
            (
                "labels changed since",
                Some(person("bo", true, false)),
                labels(&["bug"]),
                later,
                Some(reason::CHANGED_SINCE),
            ),
            (
                "permission comes before changed since",
                Some(person("bo", false, false)),
                title,
                later,
                Some(reason::NO_PERMISSION),
            ),
        ]
    }

    fn failures(rows: &[Row]) -> Vec<&'static str> {
        let repo_labels = vec!["bug".to_string(), "enhancement".to_string()];
        rows.iter()
            .filter(|(_, p, ask, updated, want)| {
                let facts = IssueFacts {
                    author: "ada",
                    updated_at: at(updated),
                    repo_labels: &repo_labels,
                };
                change_refusal(&facts, p.as_ref(), ask) != *want
            })
            .map(|r| r.0)
            .collect()
    }

    #[test]
    fn the_refusal_rule_row_by_row() {
        let rows = rows();
        let failed = failures(&rows);
        println!(
            "change_refusal: {} rows checked, {} failed",
            rows.len(),
            failed.len()
        );
        assert!(rows.len() >= 22);
        assert!(failed.is_empty(), "{failed:?}");
        let seen: std::collections::BTreeSet<_> = rows.iter().filter_map(|r| r.4).collect();
        assert_eq!(seen.len(), reason::ORDER.len(), "every reason has a row");
    }

    /// must fail: a row that expects a reader to close is reported.
    #[test]
    fn a_wrong_row_is_reported() {
        let mut rows = rows();
        rows.push((
            "a reader closes",
            Some(person("bo", false, false)),
            IssueChange {
                state: Some(StateAsk::Completed),
                ..ask()
            },
            SEEN,
            None,
        ));
        assert_eq!(failures(&rows), vec!["a reader closes"]);
    }

    #[test]
    fn the_offer_turns_off_only_what_is_refused() {
        let labels = vec![];
        let facts = IssueFacts {
            author: "ada",
            updated_at: at(SEEN),
            repo_labels: &labels,
        };
        let none = ChangeOffer::new(&facts, None);
        assert!(!none.can_state && !none.can_text && !none.can_labels && !none.can_comment);
        assert_eq!(
            none.why_not.as_deref(),
            Some(reason::NEEDS_GITHUB_AUTHORIZATION)
        );
        let triage = ChangeOffer::new(&facts, Some(&person("bo", false, true)));
        assert!(triage.can_state && !triage.can_text && triage.can_labels && triage.can_comment);
        assert_eq!(triage.why_not.as_deref(), Some(reason::NO_PERMISSION));
        let push = ChangeOffer::new(&facts, Some(&person("bo", true, false)));
        assert!(push.can_state && push.can_text && push.can_labels && push.why_not.is_none());
    }

    #[test]
    fn a_comment_needs_a_token_an_id_and_text() {
        let p = person("bo", false, false);
        let c = |id: &str, body: &str| IssueComment {
            request_id: id.into(),
            body: body.into(),
        };
        let id = "123e4567-e89b-42d3-a456-426614174000";
        assert_eq!(comment_refusal(Some(&p), &c(id, "hello")), None);
        assert_eq!(
            comment_refusal(None, &c(id, "hello")),
            Some(reason::NEEDS_GITHUB_AUTHORIZATION)
        );
        assert_eq!(
            comment_refusal(Some(&p), &c(id, " \n")),
            Some(reason::INVALID)
        );
        assert_eq!(
            comment_refusal(Some(&p), &c("x", "hello")),
            Some(reason::INVALID)
        );
        assert_eq!(
            comment_refusal(Some(&p), &c(id, &"x".repeat(BODY_MAX + 1))),
            Some(reason::INVALID)
        );
    }

    #[test]
    fn a_label_colour_is_six_hex_digits_or_nothing() {
        assert_eq!(
            IssueLabel::new("bug", Some("D73A4A")).color.as_deref(),
            Some("d73a4a")
        );
        assert_eq!(
            IssueLabel::new("bug", Some("red;background:url(x)")).color,
            None
        );
        assert_eq!(IssueLabel::new("bug", Some("fff")).color, None);
        assert_eq!(IssueLabel::new("bug", None).color, None);
    }
}
