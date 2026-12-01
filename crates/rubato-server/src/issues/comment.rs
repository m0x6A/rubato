//! `POST /api/issues/{owner}/{repo}/{number}/comments` (map-scoped, behind `same_origin`):
//! comment on an issue as the person, at most once per request id (ADR 0092, design 384 §4).
//! The row is claimed before anything is sent, as a merge is; a request that finds a row
//! answers it when it is the same person's for the same issue, and is refused when it is not.
//! A comment GitHub did not answer for stays `opening` and is never sent again.

use super::change::count;
use super::read::token;
use super::store::{self, Sent};
use super::view::{IssuePath, Refused};
use crate::auth::CurrentUser;
use crate::kernel::github::PostError;
use crate::kernel::http::Ws;
use crate::kernel::state::App;
use crate::pulls;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use rubato_protocol::issue_change::{IssuePerson, comment_refusal, reason, routes};
use rubato_protocol::{CommentState, IssueComment, IssueCommentResponse};
use serde_json::{Value, json};

type Answer = (StatusCode, Json<IssueCommentResponse>);

fn answer(s: &Sent) -> Answer {
    (
        match s.state {
            CommentState::Posted => StatusCode::OK,
            CommentState::Opening => StatusCode::ACCEPTED,
        },
        Json(IssueCommentResponse {
            state: s.state,
            url: s.url.clone(),
        }),
    )
}

pub async fn comment(
    State(app): State<App>,
    ws: Ws,
    CurrentUser(login): CurrentUser,
    Path(p): Path<IssuePath>,
    Json(req): Json<IssueComment>,
) -> Result<Answer, Refused> {
    let t = ws.key().tenant();
    let asked = format!("{}/{}", p.owner, p.repo);
    let refuse = |status: StatusCode, why: &str, extra: Value| {
        app.reject(routes::ISSUE_COMMENTS, why, &login);
        let mut v = json!({ "reason": why });
        if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        (status, Json(v))
    };
    let internal = |e: anyhow::Error| {
        tracing::error!(rubato.repo = %asked, rubato.issue = p.number, error = %format!("{e:#}"), "issue comment failed");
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
        Ok(t) => t,
        Err(e) => {
            tracing::warn!(login, error = %format!("{e:#}"), "token unavailable");
            return Err(refuse(
                StatusCode::BAD_GATEWAY,
                reason::NEEDS_GITHUB_AUTHORIZATION,
                json!({ "retry": true }),
            ));
        }
    };
    // Whether the person may comment is GitHub's to say; Rubato asks only for a token.
    let person = token.as_ref().map(|_| IssuePerson {
        login: login.clone(),
        push: false,
        triage: false,
    });
    if let Some(why) = comment_refusal(person.as_ref(), &req) {
        return Err(refuse(StatusCode::CONFLICT, why, json!({})));
    }
    let token = token.unwrap_or_default();
    // A retry or a double click gets the first press's row; anyone else's id is not theirs.
    let mine = |s: &Sent| s.login == login && s.repo == repo && s.number == p.number;
    let existing = |s: Sent| {
        if mine(&s) {
            Ok(answer(&s))
        } else {
            Err(refuse(StatusCode::CONFLICT, reason::INVALID, json!({})))
        }
    };
    if let Some(s) = store::find(&app.db, t, &req.request_id)
        .await
        .map_err(internal)?
    {
        return existing(s);
    }
    if !store::claim(
        &app.db,
        t,
        &req.request_id,
        &repo,
        p.number,
        &login,
        app.clock.now(),
    )
    .await
    .map_err(internal)?
    {
        // A concurrent request with this id inserted first; it posts.
        return match store::find(&app.db, t, &req.request_id)
            .await
            .map_err(internal)?
        {
            Some(s) => existing(s),
            None => Err(internal(anyhow::anyhow!("comment row vanished"))),
        };
    }
    match app
        .github
        .as_person()
        .comment_as(&token, &repo, p.number, &req.body)
        .await
    {
        Ok(c) => {
            store::posted(&app.db, t, &req.request_id, &c.url)
                .await
                .map_err(internal)?;
            count(t, "comment", "ok");
            tracing::info!(rubato.tenant = %t, rubato.repo = %repo, rubato.issue = p.number, login, rubato.issue.action = "comment", rubato.outcome = "ok", "issue changed");
            Ok((
                StatusCode::OK,
                Json(IssueCommentResponse {
                    state: CommentState::Posted,
                    url: Some(c.url),
                }),
            ))
        }
        Err(PostError::Refused { status }) => {
            store::forget(&app.db, t, &req.request_id)
                .await
                .map_err(internal)?;
            count(t, "comment", "refused");
            tracing::warn!(rubato.tenant = %t, rubato.repo = %repo, rubato.issue = p.number, login, status, rubato.issue.action = "comment", rubato.outcome = "refused", "issue change refused");
            Err(refuse(
                StatusCode::BAD_GATEWAY,
                reason::GITHUB_REFUSED,
                json!({ "status": status }),
            ))
        }
        Err(PostError::Unknown(e)) => {
            count(t, "comment", "unknown");
            tracing::warn!(rubato.tenant = %t, rubato.repo = %repo, rubato.issue = p.number, login, error = %e, rubato.issue.action = "comment", rubato.outcome = "unknown", "issue change sent, not confirmed");
            Ok((
                StatusCode::ACCEPTED,
                Json(IssueCommentResponse {
                    state: CommentState::Opening,
                    url: None,
                }),
            ))
        }
    }
}
