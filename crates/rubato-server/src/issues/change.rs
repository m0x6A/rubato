//! `PATCH /api/issues/{owner}/{repo}/{number}` (map-scoped, behind `same_origin`): change an
//! issue as the person (ADR 0092, design 384 §3). Shaped like `pulls/merge.rs`: the facts are
//! read fresh, any refusal sends nothing, and GitHub's own refusal changes nothing in Rubato.
//! There is no record of the request: it names values, so sending it twice ends in the same
//! issue. *Remove* closes as not planned and then deletes the issue's pins in the tenant and
//! its entries in the person's own queues.

use super::read::{read, token};
use super::view::{IssuePath, Refused};
use crate::auth::CurrentUser;
use crate::kernel::github::{IssueUpdate, WriteError};
use crate::kernel::http::Ws;
use crate::kernel::state::App;
use crate::kernel::tenancy::TenantId;
use crate::{github_poll, pins, pulls, queue};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use rubato_protocol::issue_change::{IssueFacts, change_refusal, reason, routes};
use rubato_protocol::otel::{attr, metric};
use rubato_protocol::{IssueChange, IssueChangeResponse, IssueRef, StateAsk};
use serde_json::{Value, json};

/// `rubato.issue.action` of a change.
fn action_of(req: &IssueChange) -> &'static str {
    match req.state {
        Some(StateAsk::NotPlanned) if req.leave_rubato => "remove",
        Some(StateAsk::Open) => "reopen",
        Some(_) => "close",
        None => "edit",
    }
}

pub(super) fn count(t: &TenantId, action: &'static str, outcome: &'static str) {
    use opentelemetry::KeyValue;
    use std::sync::OnceLock;
    static C: OnceLock<opentelemetry::metrics::Counter<u64>> = OnceLock::new();
    C.get_or_init(|| {
        opentelemetry::global::meter("rubato-server")
            .u64_counter(metric::ISSUES_CHANGED)
            .build()
    })
    .add(
        1,
        &[
            KeyValue::new(attr::TENANT, t.as_str().to_owned()),
            KeyValue::new(attr::ISSUE_ACTION, action),
            KeyValue::new(attr::OUTCOME, outcome),
        ],
    );
}

pub async fn change(
    State(app): State<App>,
    ws: Ws,
    CurrentUser(login): CurrentUser,
    Path(p): Path<IssuePath>,
    Json(req): Json<IssueChange>,
) -> Result<Json<IssueChangeResponse>, Refused> {
    let t = ws.key().tenant();
    let asked = format!("{}/{}", p.owner, p.repo);
    let action = action_of(&req);
    let refuse = |status: StatusCode, why: &str, extra: Value| {
        app.reject(routes::ISSUE, why, &login);
        let mut v = json!({ "reason": why });
        if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        (status, Json(v))
    };
    let internal = |e: anyhow::Error| {
        tracing::error!(rubato.repo = %asked, rubato.issue = p.number, error = %format!("{e:#}"), "issue change failed");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "reason": "internal" })),
        )
    };
    let Some(map) = app.map_of(ws.key()).await else {
        return Err(refuse(StatusCode::SERVICE_UNAVAILABLE, "no_map", json!({})));
    };
    let Some(repo) = pulls::known_repo(&app, t, &map, &asked)
        .await
        .map_err(internal)?
    else {
        return Err(refuse(
            StatusCode::NOT_FOUND,
            reason::UNKNOWN_REPO,
            json!({}),
        ));
    };
    let token = match token(&app, &login).await {
        Ok(Some(t)) => t,
        Ok(None) => {
            return Err(refuse(
                StatusCode::CONFLICT,
                reason::NEEDS_GITHUB_AUTHORIZATION,
                json!({}),
            ));
        }
        Err(e) => {
            tracing::warn!(login, error = %format!("{e:#}"), "token unavailable");
            return Err(refuse(
                StatusCode::BAD_GATEWAY,
                reason::NEEDS_GITHUB_AUTHORIZATION,
                json!({ "retry": true }),
            ));
        }
    };
    // Fresh, under its own deadline: nothing is sent on what an earlier view showed.
    let mut read = match read(&app, t, &repo, p.number, &login).await {
        Ok(Some(r)) => r,
        Ok(None) => return Err(refuse(StatusCode::NOT_FOUND, reason::NO_ISSUE, json!({}))),
        Err(e) => {
            tracing::warn!(rubato.repo = %repo, rubato.issue = p.number, error = %format!("{e:#}"), "issue view failed");
            return Err(refuse(
                StatusCode::BAD_GATEWAY,
                reason::GITHUB_FAILED,
                json!({}),
            ));
        }
    };
    let names = read.label_names();
    let facts = IssueFacts {
        author: &read.issue.author,
        updated_at: read.issue.updated_at,
        repo_labels: &names,
    };
    if let Some(why) = change_refusal(&facts, read.person.as_ref(), &req) {
        tracing::info!(rubato.repo = %repo, rubato.issue = p.number, login, rubato.reason = why, rubato.issue.action = action, "issue change refused");
        return Err(refuse(StatusCode::CONFLICT, why, json!({})));
    }
    let update = IssueUpdate {
        title: req.title.clone(),
        body: req.body.clone(),
        labels: req.labels.clone(),
        state: req.state,
    };
    let sent = app
        .github
        .as_person()
        .update_issue_as(&token, &repo, p.number, &update)
        .await;
    // Whatever GitHub answered, the poll looks now: an answer Rubato did not see may have
    // changed the issue all the same.
    github_poll::read_soon(&app);
    let issue = IssueRef::new(repo.clone(), p.number);
    match sent {
        Ok(answered) => {
            read.issue = answered;
            let mut still_pinned = false;
            if req.leave_rubato {
                let left = async {
                    let pins = pins::remove_issue(&app.db, t, &issue).await?;
                    let queued = queue::drop_own(&app.db, t, &login, &issue).await?;
                    anyhow::Ok((pins, queued))
                }
                .await;
                match left {
                    Ok((pins, queued)) => {
                        tracing::info!(rubato.tenant = %t, rubato.repo = %repo, rubato.issue = p.number, login, pins, queued, "issue removed from Rubato");
                    }
                    Err(e) => {
                        still_pinned = true;
                        tracing::warn!(rubato.tenant = %t, rubato.repo = %repo, rubato.issue = p.number, login, error = %format!("{e:#}"), "issue removed, pins kept");
                    }
                }
            }
            count(t, action, if still_pinned { "partial" } else { "ok" });
            tracing::info!(rubato.tenant = %t, rubato.repo = %repo, rubato.issue = p.number, login, rubato.issue.action = action, rubato.outcome = "ok", "issue changed");
            app.notify_in(t, "issue");
            let pinned = pins::pinned_in_tenant(&app.db, t, &issue)
                .await
                .unwrap_or(still_pinned);
            Ok(Json(IssueChangeResponse {
                detail: read.detail(&repo, p.number, pinned),
                still_pinned,
            }))
        }
        Err(WriteError::Refused { status, message }) => {
            count(t, action, "refused");
            tracing::warn!(rubato.tenant = %t, rubato.repo = %repo, rubato.issue = p.number, login, status, message, rubato.issue.action = action, rubato.outcome = "refused", "issue change refused");
            Err(refuse(
                StatusCode::BAD_GATEWAY,
                reason::GITHUB_REFUSED,
                json!({ "status": status, "message": message }),
            ))
        }
        Err(WriteError::Unknown(e)) => {
            count(t, action, "unknown");
            tracing::warn!(rubato.tenant = %t, rubato.repo = %repo, rubato.issue = p.number, login, error = %e, rubato.issue.action = action, rubato.outcome = "unknown", "issue change sent, not confirmed");
            Err(refuse(
                StatusCode::BAD_GATEWAY,
                reason::GITHUB_FAILED,
                json!({ "message": "It may have gone through: look again." }),
            ))
        }
    }
}
