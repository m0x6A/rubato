//! `ask_question` (ADR 0093): one question of this session's agent for the team. The call waits
//! a few seconds for the server to say the question was put to the team, never for the answer: a
//! person may take a day. Only while the link is up and to a server that announced `topics`, so an
//! agent never believes a question was asked that nobody will see.

use super::AgentMcp;
use super::tools::{Called, refused, text};
use crate::sessions::AssignmentView;
use chrono::Utc;
use rubato_protocol::topic::{limits, reason};
use rubato_protocol::{
    AgentQuestion, AgentQuestionResult, CompanionMessage, capability, is_map_id,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::oneshot;
use uuid::Uuid;

/// The calls waiting for an `AgentQuestionResult`, by question id.
#[derive(Default)]
pub(super) struct Waiters(Mutex<HashMap<Uuid, oneshot::Sender<AgentQuestionResult>>>);

/// The server's answer: the call waiting for it answers.
pub(super) fn on_result(st: &AgentMcp, r: AgentQuestionResult) {
    if let Some(tx) = st.question_waiters.0.lock().unwrap().remove(&r.id) {
        let _ = tx.send(r);
    }
}

/// `rubato.reason` takes only the protocol's own names, never a string the server sent.
fn known(r: &str) -> &'static str {
    [
        reason::TOO_MANY,
        reason::EMPTY,
        reason::TOO_LONG,
        reason::FAILED,
        "no_workspace",
        "not_this_companion",
    ]
    .into_iter()
    .find(|k| *k == r)
    .unwrap_or("other")
}

/// The question `args` ask, or why they ask none.
fn parse(view: &AssignmentView, args: &Value) -> Result<AgentQuestion, &'static str> {
    let field = |key: &str, max: usize| {
        let s = args.get(key).and_then(Value::as_str).unwrap_or("").trim();
        if s.chars().count() > max {
            return Err(reason::TOO_LONG);
        }
        Ok((!s.is_empty()).then(|| s.to_owned()))
    };
    let text = field("question", limits::TEXT_MAX_CHARS)?.ok_or(reason::EMPTY)?;
    let why = field("why", limits::WHY_MAX_CHARS)?;
    let options: Vec<String> = args
        .get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|o| o.trim().to_owned())
        .filter(|o| !o.is_empty())
        .collect();
    if options.len() > limits::OPTIONS_MAX {
        return Err(reason::TOO_MANY);
    }
    if options
        .iter()
        .any(|o| o.chars().count() > limits::OPTION_MAX_CHARS)
    {
        return Err(reason::TOO_LONG);
    }
    Ok(AgentQuestion {
        id: Uuid::new_v4(),
        launch_id: view.launch_id,
        text,
        why,
        options,
        part: args
            .get("part")
            .and_then(Value::as_str)
            .filter(|p| is_map_id(p))
            .map(str::to_owned),
        at: Utc::now(),
    })
}

pub(super) async fn ask(st: &AgentMcp, view: &AssignmentView, args: &Value) -> Called {
    let q = match parse(view, args) {
        Ok(q) => q,
        Err(why) => {
            return Called {
                result: text(&json!({"error": why}), true),
                outcome: "error",
                reason: "arguments",
            };
        }
    };
    let takes = st
        .server_capabilities
        .lock()
        .unwrap()
        .iter()
        .any(|c| c == capability::TOPICS);
    if !takes {
        return refused(
            "server_too_old",
            "this Rubato takes no questions; ask in your reply instead",
        );
    }
    let id = q.id;
    let (tx, rx) = oneshot::channel();
    st.question_waiters.0.lock().unwrap().insert(id, tx);
    if !*st.link.borrow() || st.out.send(CompanionMessage::AgentQuestion(q)).is_err() {
        st.question_waiters.0.lock().unwrap().remove(&id);
        return refused(
            "link_down",
            "Rubato is not connected; nothing was asked. Ask again later, or in your reply",
        );
    }
    match tokio::time::timeout(Duration::from_secs(limits::RESULT_WAIT_SECS), rx).await {
        Ok(Ok(AgentQuestionResult { refused: None, .. })) => Called {
            result: text(
                &json!({"asked": true, "id": id, "answer": "comes later, as a message in this session"}),
                false,
            ),
            outcome: "ok",
            reason: "",
        },
        Ok(Ok(AgentQuestionResult {
            refused: Some(why), ..
        })) => refused(
            known(&why),
            match known(&why) {
                reason::TOO_MANY => {
                    "this session has as many open questions as it may; nothing was asked"
                }
                _ => "Rubato did not take it; nothing was asked. Ask in your reply instead",
            },
        ),
        // Sent, and kept for a resend if the link dropped: not to be asked a second time.
        _ => {
            st.question_waiters.0.lock().unwrap().remove(&id);
            Called {
                result: text(
                    &json!({"asked": "unconfirmed", "id": id, "message": "sent, and Rubato has not confirmed it yet; do not ask it again, and say in your reply that you asked"}),
                    false,
                ),
                outcome: "pending",
                reason: "",
            }
        }
    }
}
