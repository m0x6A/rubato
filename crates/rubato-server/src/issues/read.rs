//! Everything the view and the refusal rule need about one issue, read through the port: the
//! issue and the repo's labels as the installation, the person's permission with their token.
//! One deadline over all three, so a slow GitHub ends here as `github_failed` and not as the
//! limits layer's bare 504 (design 384 §1).

use crate::auth::{self, TokenError};
use crate::kernel::github::IssueFull;
use crate::kernel::state::App;
use crate::kernel::tenancy::TenantId;
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rubato_protocol::issue_change::{ChangeOffer, IssueFacts, IssuePerson};
use rubato_protocol::{IssueDetail, IssueLabel, IssueRef, IssueState};
use std::time::Duration;

/// How long the reads of one request may take together. Short in tests, which wait it out
/// against a fake that never answers.
pub const READ_DEADLINE: Duration = if cfg!(test) {
    Duration::from_millis(200)
} else {
    Duration::from_secs(10)
};

/// What was read for one request.
pub struct Read {
    pub issue: IssueFull,
    pub repo_labels: Vec<IssueLabel>,
    /// `None` without a usable token, or when GitHub would not say what the person may do.
    pub person: Option<IssuePerson>,
    pub read_at: DateTime<Utc>,
}

impl Read {
    pub fn label_names(&self) -> Vec<String> {
        self.repo_labels.iter().map(|l| l.name.clone()).collect()
    }

    pub fn detail(&self, repo: &str, number: u64, pinned: bool) -> IssueDetail {
        let names = self.label_names();
        let facts = IssueFacts {
            author: &self.issue.author,
            updated_at: self.issue.updated_at,
            repo_labels: &names,
        };
        IssueDetail {
            issue: IssueRef::new(repo.to_owned(), number),
            title: self.issue.title.clone(),
            body: self.issue.body.clone(),
            state: if self.issue.state == "closed" {
                IssueState::Closed
            } else {
                IssueState::Open
            },
            state_reason: self.issue.state_reason.clone(),
            labels: self.issue.labels.clone(),
            author: self.issue.author.clone(),
            url: self.issue.url.clone(),
            updated_at: self.issue.updated_at,
            repo_labels: self.repo_labels.clone(),
            offer: ChangeOffer::new(&facts, self.person.as_ref()),
            read_at: self.read_at,
            pinned,
        }
    }
}

/// The person's token, or why there is none: `Ok(None)` when none is stored or GitHub rejected
/// it, `Err` when the server could not tell.
pub async fn token(app: &App, login: &str) -> Result<Option<String>, anyhow::Error> {
    // The local stand-in has one person and no tokens (dev runs only).
    if app.github.acts_without_token() {
        return Ok(Some(String::new()));
    }
    match auth::access_token(app, login).await {
        Ok(t) => Ok(Some(t)),
        Err(TokenError::NotStored | TokenError::Rejected) => Ok(None),
        Err(TokenError::Failed(e)) => Err(e),
    }
}

async fn person(app: &App, login: &str, repo: &str) -> Option<IssuePerson> {
    let token = match token(app, login).await {
        Ok(Some(t)) => t,
        Ok(None) => return None,
        Err(e) => {
            tracing::warn!(login, error = %format!("{e:#}"), "token unavailable");
            return None;
        }
    };
    match app.github.as_person().repo_as(&token, repo).await {
        Ok(a) => Some(IssuePerson {
            login: login.to_owned(),
            push: a.push,
            triage: a.triage,
        }),
        Err(e) => {
            tracing::warn!(login, rubato.repo = repo, error = %format!("{e:#}"), "repo not readable as the person");
            None
        }
    }
}

/// Read `repo#number` for `login`. `Ok(None)` when GitHub has no such issue.
pub async fn read(
    app: &App,
    t: &TenantId,
    repo: &str,
    number: u64,
    login: &str,
) -> Result<Option<Read>> {
    let gh = app.github.within(t, repo);
    let all = async {
        tokio::join!(
            gh.issue_detail(repo, number),
            gh.repo_labels(repo),
            person(app, login, repo),
        )
    };
    let (issue, repo_labels, person) = tokio::time::timeout(READ_DEADLINE, all)
        .await
        .context("GitHub did not answer in time")?;
    let Some(issue) = issue? else {
        return Ok(None);
    };
    Ok(Some(Read {
        issue,
        // The labels only feed the edit form: without them the issue still reads.
        repo_labels: repo_labels.unwrap_or_else(|e| {
            tracing::warn!(rubato.repo = repo, error = %format!("{e:#}"), "repo labels unreadable");
            vec![]
        }),
        person,
        read_at: Utc::now(),
    }))
}
