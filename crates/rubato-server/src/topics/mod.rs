//! Slice `topics`: what a team and its agents work out together (ADR 0093, plan 400). A topic is
//! a question, changes asked of a draft, a request to look at one, an agreement on a seam or a
//! goal. People raise and act on topics as themselves; a launched agent may ask a question, and
//! nothing else. An answer or a request for changes reaches an agent only when its owner passes
//! it on, as the owner's own message to their own session (ADR 0050, ADR 0051).
//!
//! Owns tables `topics`, `topic_issues`, `topic_agrees` and `topic_replies`. Who a topic waits
//! for is derived on every read (`rubato_protocol::topic::waits_for`), never stored, and no topic
//! is an input to progress. Names `auth`, `tenants` (who is in the team), `launch` (whose launch
//! asked), `plan_drafts` (whose draft, and its newest revision), `rooms` (unread rooms, call-in
//! requests, the talk before the plan) and `session_messages` (passing on). `admin`, `approve`,
//! `plan_status` and `companion_link` name it.

mod acts;
mod context;
mod handlers;
mod store;

#[cfg(test)]
mod tests;

pub use acts::{leave_person, on_approved, on_question, open_changes, record_gauges};
pub use context::team_context;
pub use handlers::{act, list, raise};
