//! `GET /api/issues/{owner}/{repo}/{number}` (map-scoped): an issue's view with what the person
//! may do to it (ADR 0092, design 384 §1). Any issue of a repo the workspace's map names and the
//! installation covers; any other repo is 404 `unknown_repo`, so the route cannot read arbitrary
//! repos through the installation.

use super::read::read;
use crate::auth::CurrentUser;
use crate::kernel::http::Ws;
use crate::kernel::state::App;
use crate::{pins, pulls};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use rubato_protocol::issue_change::reason;
use rubato_protocol::otel::{attr, metric};
use rubato_protocol::{IssueDetail, IssueRef};
use serde_json::{Value, json};

pub(super) type Refused = (StatusCode, Json<Value>);

#[derive(serde::Deserialize)]
pub struct IssuePath {
    pub(super) owner: String,
    pub(super) repo: String,
    pub(super) number: u64,
}

impl IssuePath {
    #[cfg(test)]
    pub(super) fn of(repo: &str, number: u64) -> Self {
        let (owner, name) = repo.split_once('/').expect("owner/name");
        Self {
            owner: owner.into(),
            repo: name.into(),
            number,
        }
    }
}

fn count(outcome: &'static str) {
    use opentelemetry::KeyValue;
    use std::sync::OnceLock;
    static C: OnceLock<opentelemetry::metrics::Counter<u64>> = OnceLock::new();
    C.get_or_init(|| {
        opentelemetry::global::meter("rubato-server")
            .u64_counter(metric::ISSUES_VIEW_FETCHES)
            .build()
    })
    .add(1, &[KeyValue::new(attr::OUTCOME, outcome)]);
}

pub async fn issue_view(
    State(app): State<App>,
    ws: Ws,
    CurrentUser(login): CurrentUser,
    Path(p): Path<IssuePath>,
) -> Result<Json<IssueDetail>, Refused> {
    let fail = |status: StatusCode, why: &str| (status, Json(json!({ "reason": why })));
    let asked = format!("{}/{}", p.owner, p.repo);
    let t = ws.key().tenant();
    let Some(map) = app.map_of(ws.key()).await else {
        return Err(fail(StatusCode::SERVICE_UNAVAILABLE, "no_map"));
    };
    let failed = |e: anyhow::Error| {
        count("failed");
        tracing::warn!(rubato.repo = %asked, rubato.issue = p.number, error = %format!("{e:#}"), "issue view failed");
        fail(StatusCode::BAD_GATEWAY, reason::GITHUB_FAILED)
    };
    let repo = match pulls::known_repo(&app, t, &map, &asked).await {
        Ok(Some(r)) => r,
        Ok(None) => return Err(fail(StatusCode::NOT_FOUND, reason::UNKNOWN_REPO)),
        Err(e) => return Err(failed(e)),
    };
    let read = match read(&app, t, &repo, p.number, &login).await {
        Ok(Some(r)) => r,
        Ok(None) => {
            count("no_issue");
            return Err(fail(StatusCode::NOT_FOUND, reason::NO_ISSUE));
        }
        Err(e) => return Err(failed(e)),
    };
    let issue = IssueRef::new(repo.clone(), p.number);
    let pinned = pins::pinned_in_tenant(&app.db, t, &issue)
        .await
        .map_err(failed)?;
    count("fetched");
    Ok(Json(read.detail(&repo, p.number, pinned)))
}
