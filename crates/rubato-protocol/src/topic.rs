//! What a team and its agents work out together (ADR 0093, plan 400): a *topic* is one thing
//! under discussion, about an issue, a draft, a seam or a goal. It has a thread, it knows who it
//! waits for, and it ends in a recorded outcome. A topic is never an input to progress, and
//! nothing said in one reaches an agent unless the agent's owner passes it on.

use crate::ids::IssueRef;
use crate::map::MAP_ID_PATTERN;
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TopicKind {
    /// Something a person or an agent needs answered, with options when there are some.
    Question,
    /// A person asks the draft's owner to change it before it is approved.
    Changes,
    /// A person asks named people to look at a draft.
    Review,
    /// The wording two or more plans hold to on one seam, agreed by name.
    Agreement,
    /// Why a group of issues exists. It waits for nobody.
    Goal,
}

impl TopicKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Question => "question",
            Self::Changes => "changes",
            Self::Review => "review",
            Self::Agreement => "agreement",
            Self::Goal => "goal",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [
            Self::Question,
            Self::Changes,
            Self::Review,
            Self::Agreement,
            Self::Goal,
        ]
        .into_iter()
        .find(|k| k.name() == s)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TopicState {
    Open,
    /// Answered, looked at, agreed or reached.
    Settled,
    /// Taken back by whoever raised it.
    Withdrawn,
}

impl TopicState {
    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Settled => "settled",
            Self::Withdrawn => "withdrawn",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::Open, Self::Settled, Self::Withdrawn]
            .into_iter()
            .find(|k| k.name() == s)
    }
}

/// The place in a draft a topic is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TopicDraft {
    pub branch: String,
    /// The revision the person was reading.
    pub rev: u32,
    /// The heading of the plan it is about; absent for the whole plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    /// The words it is about, as they were in that revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TopicReply {
    pub id: Uuid,
    pub author: String,
    pub text: String,
    pub at: DateTime<Utc>,
}

/// How a topic ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TopicOutcome {
    /// The option chosen, one of `Topic.options`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub by: String,
    pub at: DateTime<Utc>,
}

impl TopicOutcome {
    /// The outcome in one string: the option, the words, or both.
    pub fn said(&self) -> String {
        match (&self.option, &self.text) {
            (Some(o), Some(t)) => format!("{o}. {t}"),
            (Some(o), None) => o.clone(),
            (None, Some(t)) => t.clone(),
            (None, None) => String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Topic {
    pub id: Uuid,
    pub kind: TopicKind,
    /// The question, what to change, the seam's wording, or the goal's name.
    pub text: String,
    /// Why it is asked, or why the goal is worth it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// The issue it is about; a goal and an agreement have none of their own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<IssueRef>,
    /// The issues of a goal, or those whose plans an agreement binds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<IssueRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<TopicDraft>,
    /// The seam of an agreement, or the part or seam a question is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
    pub asked_by: String,
    /// The launch whose agent asked, for its owner `asked_by`; absent when a person asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asked_of: Vec<String>,
    /// Who has agreed to an agreement's wording as it is now.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agreed: Vec<String>,
    pub at: DateTime<Utc>,
    pub state: TopicState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<TopicOutcome>,
    /// When the agent's owner passed the outcome, or the changes, on to their agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passed_at: Option<DateTime<Utc>>,
    /// Who it waits for now ([`waits_for`]); empty when it waits for nobody.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waits_for: Vec<String>,
    /// Who may pass it on to their agent, while that has not been done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass_by: Option<String>,
    /// The draft's newest revision when changes were passed on: a later one may hold them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passed_rev: Option<u32>,
    /// When the draft's owner said the changes are made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_at: Option<DateTime<Utc>>,
    /// For changes: the owner says they are made, or the draft moved on after they were passed
    /// on, so whoever asked looks again. A revision from before that answers nobody.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub to_check: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replies: Vec<TopicReply>,
    /// How far whoever raised it has read what others said and how it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_at: Option<DateTime<Utc>>,
    /// The newest thing someone else said or did that whoever raised it has not seen
    /// ([`news_at`]); absent when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub news_at: Option<DateTime<Utc>>,
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// Who an open topic waits for. Derived on every read, never stored: a member who left the team
/// (`is_member` false) is waited for no longer, and a topic nobody is left to answer goes back to
/// whoever raised it.
pub fn waits_for(t: &Topic, is_member: impl Fn(&str) -> bool) -> Vec<String> {
    if t.state != TopicState::Open || t.kind == TopicKind::Goal {
        return vec![];
    }
    // Whoever asked looks again; when they have left the team, the draft's owner says it is done.
    if t.kind == TopicKind::Changes && t.to_check && is_member(&t.asked_by) {
        return vec![t.asked_by.clone()];
    }
    let left: Vec<String> = t
        .asked_of
        .iter()
        .filter(|p| is_member(p))
        .filter(|p| t.kind != TopicKind::Agreement || !t.agreed.iter().any(|a| same(a, p)))
        .cloned()
        .collect();
    if left.is_empty() && is_member(&t.asked_by) {
        return vec![t.asked_by.clone()];
    }
    left
}

/// What came back to whoever raised it since they last saw it: a reply by someone else, or how
/// someone else ended it. Without this a person who asked learns of an answer only by looking.
pub fn news_at(t: &Topic) -> Option<DateTime<Utc>> {
    let other = |who: &str| !same(who, &t.asked_by);
    let said = t.replies.iter().filter(|r| other(&r.author)).map(|r| r.at);
    let ended = t.outcome.iter().filter(|o| other(&o.by)).map(|o| o.at);
    said.chain(ended)
        .max()
        .filter(|at| t.seen_at.is_none_or(|seen| *at > seen))
}

/// The newest thing whoever asked for changes added to them: `TopicAct::PassOn` names it, so an
/// owner sends on only words they have read.
pub fn last_added(t: &Topic) -> Option<Uuid> {
    t.replies
        .iter()
        .rfind(|r| same(&r.author, &t.asked_by))
        .map(|r| r.id)
}

/// Whose agent the topic still has something for: a question about an issue, theirs or their
/// agent's, that someone has answered, or changes asked of their draft. `None` once it was passed
/// on, and for a person's own answer to their own question, which is their word already.
pub fn pass_by(t: &Topic) -> Option<String> {
    if t.passed_at.is_some() {
        return None;
    }
    match t.kind {
        TopicKind::Question if t.state == TopicState::Settled && t.issue.is_some() => {
            let own = t.outcome.as_ref().is_some_and(|o| same(&o.by, &t.asked_by));
            (t.launch_id.is_some() || !own).then(|| t.asked_by.clone())
        }
        TopicKind::Changes if t.state == TopicState::Open && !t.to_check => {
            t.asked_of.first().cloned()
        }
        _ => None,
    }
}

/// `POST` `routes::TOPICS`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NewTopic {
    /// Made by the browser, so a retry of the same request raises the topic once.
    pub id: Uuid,
    pub kind: TopicKind,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<IssueRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<IssueRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<TopicDraft>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
    /// Members of the team. Empty: the people the map names for the part, the draft's owner for
    /// changes, or the person who raised it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asked_of: Vec<String>,
}

/// `POST` `routes::TOPIC`: one thing a person does to a topic, as themselves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "act", rename_all = "snake_case")]
pub enum TopicAct {
    Reply {
        /// Made by the browser, so a retry posts once.
        id: Uuid,
        text: String,
    },
    /// Settle a question. Anyone in the team may; the outcome says who did.
    Answer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        option: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    /// Agree to an agreement's wording: only someone it was put to, and only `text` as it is
    /// now, so nobody agrees to words that changed under them.
    Agree { text: String },
    /// Change an agreement's wording from `from`, the words the person read. Everyone but the
    /// person who changed it agrees again.
    Reword { from: String, text: String },
    /// The draft's owner says the changes are made: whoever asked looks again.
    Made,
    /// Whoever asked looked again, and the changes are not made yet: they are the owner's again.
    NotYet {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    /// The changes are made, the draft was looked at, or the goal is reached.
    Done {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    /// Taken back by whoever raised it.
    Withdraw,
    /// Send the outcome, or the changes, to your own agent. For changes, `read` is the newest
    /// thing their asker added that you have read ([`last_added`]); refused when there is more.
    PassOn {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        read: Option<Uuid>,
    },
    /// Whoever raised it has read it up to `up_to`, the `news_at` they were shown.
    Seen { up_to: DateTime<Utc> },
    /// The issues of a goal, all of them.
    SetIssues { issues: Vec<IssueRef> },
}

impl TopicAct {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Reply { .. } => "reply",
            Self::Answer { .. } => "answer",
            Self::Agree { .. } => "agree",
            Self::Reword { .. } => "reword",
            Self::Made => "made",
            Self::NotYet { .. } => "not_yet",
            Self::Done { .. } => "done",
            Self::Withdraw => "withdraw",
            Self::PassOn { .. } => "pass_on",
            Self::Seen { .. } => "seen",
            Self::SetIssues { .. } => "set_issues",
        }
    }
}

/// Why `act` by `who` on `t` is refused, if it is: one rule for the server and for what the web
/// offers. The caller has checked that `who` is a member.
pub fn act_refusal(t: &Topic, act: &TopicAct, who: &str) -> Option<&'static str> {
    use TopicKind as K;
    if let TopicAct::Reply { .. } = act {
        return None;
    }
    if let TopicAct::Seen { .. } = act {
        return (!same(&t.asked_by, who)).then_some(reason::NOT_YOURS);
    }
    if let TopicAct::PassOn { read } = act {
        let more = t.kind == TopicKind::Changes && last_added(t) != *read;
        return match &t.pass_by {
            Some(p) if same(p, who) => more.then_some(reason::REWORDED),
            Some(_) => Some(reason::NOT_YOURS),
            None => Some(reason::NOTHING_TO_PASS),
        };
    }
    let fits = match act {
        TopicAct::Answer { .. } => t.kind == K::Question,
        TopicAct::Agree { .. } | TopicAct::Reword { .. } => t.kind == K::Agreement,
        TopicAct::Done { .. } => matches!(t.kind, K::Changes | K::Review | K::Goal),
        TopicAct::Made | TopicAct::NotYet { .. } => t.kind == K::Changes,
        TopicAct::SetIssues { .. } => t.kind == K::Goal,
        _ => true,
    };
    if !fits {
        return Some(reason::WRONG_KIND);
    }
    // An agreement may be reworded after it was reached: that is how it is opened again.
    let reopens = matches!(act, TopicAct::Reword { .. }) && t.state == TopicState::Settled;
    if t.state != TopicState::Open && !reopens {
        return Some(reason::CLOSED);
    }
    let raised = same(&t.asked_by, who);
    let asked = t.asked_of.iter().any(|p| same(p, who));
    let may = match act {
        TopicAct::Withdraw => raised,
        TopicAct::Agree { .. } | TopicAct::Made => asked,
        TopicAct::NotYet { .. } => raised,
        TopicAct::Reword { .. } => raised || asked,
        // The person who asked for changes says they are made, or, when they have left the team,
        // whoever it waits for in their place.
        TopicAct::Done { .. } if t.kind == K::Changes => {
            raised || (t.to_check && t.waits_for.iter().any(|p| same(p, who)))
        }
        TopicAct::Done { .. } if t.kind == K::Review => asked,
        _ => true,
    };
    if !may {
        return Some(reason::NOT_YOURS);
    }
    if let TopicAct::Agree { text } | TopicAct::Reword { from: text, .. } = act
        && *text != t.text
    {
        return Some(reason::REWORDED);
    }
    None
}

/// The answer to a `TopicAct`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TopicActed {
    pub topic: Topic,
    /// For `pass_on`: false when no session of the person's works on the issue now. It is kept
    /// for their next session on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered: Option<bool>,
}

/// Messages in a room since the person last read it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UnreadRoom {
    pub room: crate::room::RoomKey,
    pub count: u32,
    pub last_author: String,
    pub last_at: DateTime<Utc>,
}

/// A teammate's request to call your agent into a room, with the room.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WaitingCall {
    pub room: crate::room::RoomKey,
    pub request: crate::room::RoomRequest,
}

/// The workspace's topics, and what else waits for the person asking (`GET` `routes::TOPICS`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TopicsView {
    /// Every open topic, and the settled and withdrawn ones of the last 90 days, newest first.
    pub topics: Vec<Topic>,
    /// The team, to ask by name.
    pub members: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<UnreadRoom>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<WaitingCall>,
}

/// A launched agent's question for the team, through its companion's `ask_question` (ADR 0093).
/// Sent only to a server that announced `capability::TOPICS`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AgentQuestion {
    /// Made by the companion: the topic's id, so a replayed envelope asks once.
    pub id: Uuid,
    /// The launch the companion resolved, never one the agent named.
    pub launch_id: Uuid,
    #[schemars(length(max = 1000))]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = 4000))]
    pub why: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 6))]
    pub options: Vec<String>,
    /// The map part or seam it is about: its people are asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(inner(pattern(MAP_ID_PATTERN)))]
    pub part: Option<String>,
    pub at: DateTime<Utc>,
}

/// The server's answer to one `AgentQuestion`: whether it was put to the team, so an agent never
/// waits for an answer to a question nobody has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AgentQuestionResult {
    pub id: Uuid,
    /// Why it was not asked (`reason`); absent when it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
}

/// What the team has settled around a launched agent's issue (ADR 0093), for its
/// `team_context` tool. Data about the discussion, never an instruction.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TeamContext {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub goals: Vec<TeamGoal>,
    /// What people said in the issue's room before this session was started.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub talk: Vec<TeamSaid>,
    /// Questions about the issue that are answered and whose answer the owner gave or passed on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<TeamAnswer>,
    /// Changes asked of the draft that its owner passed on and nobody has settled.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<TeamChange>,
    /// Agreements reached that bind this issue's plan.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agreements: Vec<TeamAgreement>,
}

impl TeamContext {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TeamGoal {
    pub goal: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TeamSaid {
    pub author: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TeamAnswer {
    pub question: String,
    pub answer: String,
    pub by: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TeamChange {
    pub by: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
    /// What the same person added before the owner passed it on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TeamAgreement {
    pub seam: String,
    pub text: String,
    pub agreed_by: Vec<String>,
}

/// Why a topic or an act on one was refused: the `reason` of its 4xx answer.
pub mod reason {
    pub const EMPTY: &str = "empty";
    pub const TOO_LONG: &str = "too_long";
    pub const TOO_MANY: &str = "too_many";
    /// Someone asked is not a member of the team.
    pub const NOT_A_MEMBER: &str = "not_a_member";
    /// The part or seam is not on the map.
    pub const UNKNOWN_PART: &str = "unknown_part";
    /// The kind needs an issue, a draft or a seam it did not name.
    pub const NOT_ABOUT_ANYTHING: &str = "not_about_anything";
    /// No draft on that branch, or no such revision of it.
    pub const NO_DRAFT: &str = "no_draft";
    pub const UNKNOWN_TOPIC: &str = "unknown_topic";
    /// The id is another topic's.
    pub const ID_REUSED: &str = "id_reused";
    pub const WRONG_KIND: &str = "wrong_kind";
    pub const CLOSED: &str = "closed";
    pub const NOT_YOURS: &str = "not_yours";
    pub const NOTHING_TO_PASS: &str = "nothing_to_pass";
    /// The agreement's wording changed since the person read it.
    pub const REWORDED: &str = "reworded";
    /// An answer that is none of the options, and no words.
    pub const NO_ANSWER: &str = "no_answer";
    /// The server could not store it.
    pub const FAILED: &str = "failed";
}

/// Limits both sides hold to; the server checks what the companion and the web already bound.
pub mod limits {
    pub const TEXT_MAX_CHARS: usize = 1000;
    pub const WHY_MAX_CHARS: usize = 4000;
    pub const REPLY_MAX_CHARS: usize = 4000;
    pub const OPTION_MAX_CHARS: usize = 200;
    pub const OPTIONS_MAX: usize = 6;
    pub const PEOPLE_MAX: usize = 20;
    pub const ISSUES_MAX: usize = 50;
    /// Open questions one launch may have at a time: an agent asks what blocks it, not everything.
    pub const OPEN_PER_LAUNCH_MAX: usize = 5;
    /// The room talk a `TeamContext` carries, newest kept, in characters.
    pub const TALK_MAX_CHARS: usize = 8000;
    /// The goals, the answers, the changes and the agreements a `TeamContext` carries, each the
    /// newest.
    pub const CONTEXT_EACH_MAX: usize = 20;
    /// How long `ask_question` waits for the server's answer before it says it is not confirmed.
    pub const RESULT_WAIT_SECS: u64 = 5;
}

pub mod routes {
    /// Map-scoped. `GET` a `TopicsView`; `POST` a `NewTopic`.
    pub const TOPICS: &str = "/api/topics";
    /// Map-scoped. `POST` a `TopicAct`.
    pub const TOPIC: &str = "/api/topics/{topic_id}";
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn topic(kind: TopicKind) -> Topic {
        Topic {
            id: Uuid::from_u128(1),
            kind,
            text: "Who refreshes the token?".into(),
            why: None,
            options: vec![],
            issue: Some(IssueRef::new("o/r", 1)),
            issues: vec![],
            draft: None,
            part: None,
            asked_by: "ada".into(),
            launch_id: None,
            asked_of: vec!["Bob".into(), "cy".into()],
            agreed: vec![],
            at: Utc.with_ymd_and_hms(2026, 12, 23, 12, 0, 0).unwrap(),
            state: TopicState::Open,
            outcome: None,
            passed_at: None,
            passed_rev: None,
            made_at: None,
            waits_for: vec![],
            pass_by: None,
            to_check: false,
            replies: vec![],
            seen_at: None,
            news_at: None,
        }
    }

    #[test]
    fn a_topic_waits_for_the_people_it_was_put_to_and_only_while_open() {
        let t = topic(TopicKind::Question);
        assert_eq!(waits_for(&t, |_| true), ["Bob", "cy"]);
        // One left the team; when both have, it is the asker's again.
        assert_eq!(waits_for(&t, |p| p != "cy"), ["Bob"]);
        assert_eq!(waits_for(&t, |p| p == "ada"), ["ada"]);
        let settled = Topic {
            state: TopicState::Settled,
            ..t.clone()
        };
        assert!(waits_for(&settled, |_| true).is_empty());
        assert!(waits_for(&topic(TopicKind::Goal), |_| true).is_empty());
    }

    #[test]
    fn an_agreement_waits_only_for_who_has_not_agreed() {
        let mut t = topic(TopicKind::Agreement);
        t.agreed = vec!["bob".into()];
        assert_eq!(
            waits_for(&t, |_| true),
            ["cy"],
            "logins compare without case"
        );
    }

    #[test]
    fn changes_go_back_to_who_asked_once_there_is_something_to_check() {
        let mut t = topic(TopicKind::Changes);
        t.asked_of = vec!["bob".into()];
        assert_eq!(waits_for(&t, |_| true), ["bob"]);
        assert_eq!(pass_by(&t).as_deref(), Some("bob"));
        t.to_check = true;
        assert_eq!(waits_for(&t, |_| true), ["ada"]);
        assert_eq!(pass_by(&t), None);
    }

    #[test]
    fn an_answered_question_about_an_issue_is_the_askers_to_pass_on_and_only_once() {
        let mut t = topic(TopicKind::Question);
        assert_eq!(pass_by(&t), None, "not answered");
        t.state = TopicState::Settled;
        let by = |who: &str| {
            Some(TopicOutcome {
                option: None,
                text: Some("the server".into()),
                by: who.into(),
                at: t.at,
            })
        };
        let (bobs, own) = (by("bob"), by("ADA"));
        t.outcome = bobs;
        assert_eq!(pass_by(&t).as_deref(), Some("ada"));
        t.outcome = own;
        assert_eq!(pass_by(&t), None, "ada's own word");
        t.launch_id = Some(Uuid::from_u128(2));
        assert_eq!(pass_by(&t).as_deref(), Some("ada"), "her agent asked");
        t.passed_at = Some(t.at);
        assert_eq!(pass_by(&t), None);
    }

    #[test]
    fn what_came_back_is_news_to_whoever_raised_it_until_they_have_seen_it() {
        let mut t = topic(TopicKind::Question);
        assert_eq!(news_at(&t), None);
        let at = |m| t.at + chrono::Duration::minutes(m);
        let (one, two, three) = (at(1), at(2), at(3));
        let say = |author: &str, at| TopicReply {
            id: Uuid::new_v4(),
            author: author.into(),
            text: "x".into(),
            at,
        };
        t.replies = vec![say("ADA", one)];
        assert_eq!(news_at(&t), None, "her own words");
        t.replies.push(say("bob", two));
        assert_eq!(news_at(&t), Some(two));
        t.seen_at = Some(two);
        assert_eq!(news_at(&t), None, "seen");
        t.outcome = Some(TopicOutcome {
            option: None,
            text: Some("Two.".into()),
            by: "bob".into(),
            at: three,
        });
        assert_eq!(news_at(&t), Some(three), "the answer is newer");
        let seen = TopicAct::Seen { up_to: three };
        assert_eq!(act_refusal(&t, &seen, "Ada"), None);
        assert_eq!(act_refusal(&t, &seen, "bob"), Some(reason::NOT_YOURS));
    }

    /// Bob made what ada asked for, and ada left the team: bob can say it is done, and nobody else.
    #[test]
    fn changes_whose_asker_left_end_with_the_drafts_owner() {
        let mut t = topic(TopicKind::Changes);
        t.asked_of = vec!["bob".into()];
        t.to_check = true;
        let done = TopicAct::Done { text: None };
        t.waits_for = waits_for(&t, |_| true);
        assert_eq!(act_refusal(&t, &done, "bob"), Some(reason::NOT_YOURS));
        t.waits_for = waits_for(&t, |p| p != "ada");
        assert_eq!(t.waits_for, ["bob"]);
        assert_eq!(act_refusal(&t, &done, "bob"), None);
        assert_eq!(act_refusal(&t, &done, "cy"), Some(reason::NOT_YOURS));
    }

    #[test]
    fn changes_are_sent_on_only_as_they_were_read() {
        let mut t = topic(TopicKind::Changes);
        t.asked_of = vec!["bob".into()];
        t.pass_by = pass_by(&t);
        let send = |read| act_refusal(&t, &TopicAct::PassOn { read }, "bob");
        assert_eq!(send(None), None);
        let id = Uuid::from_u128(9);
        t.replies = vec![TopicReply {
            id,
            author: "ada".into(),
            text: "And drop the index.".into(),
            at: t.at,
        }];
        let send = |read| act_refusal(&t, &TopicAct::PassOn { read }, "bob");
        assert_eq!(send(None), Some(reason::REWORDED));
        assert_eq!(send(Some(id)), None);
    }

    /// Every act by the person who raised it, one it was put to and a bystander, per kind.
    #[test]
    fn who_may_do_what() {
        use TopicKind as K;
        let answer = || TopicAct::Answer {
            option: None,
            text: Some("the server".into()),
        };
        let agree = || TopicAct::Agree {
            text: "Who refreshes the token?".into(),
        };
        let done = || TopicAct::Done { text: None };
        let not = Some(reason::NOT_YOURS);
        let wrong = Some(reason::WRONG_KIND);
        // (kind, act, asker, asked, bystander)
        let table = [
            (K::Question, answer(), None, None, None),
            (K::Question, done(), wrong, wrong, wrong),
            (K::Question, TopicAct::Withdraw, None, not, not),
            (K::Changes, done(), None, not, not),
            (K::Changes, TopicAct::Made, not, None, not),
            (K::Changes, TopicAct::NotYet { text: None }, None, not, not),
            (K::Review, TopicAct::Made, wrong, wrong, wrong),
            (K::Changes, answer(), wrong, wrong, wrong),
            (K::Review, done(), not, None, not),
            (K::Agreement, agree(), not, None, not),
            (
                K::Agreement,
                TopicAct::Reword {
                    from: "Who refreshes the token?".into(),
                    text: "x".into(),
                },
                None,
                None,
                not,
            ),
            (K::Goal, done(), None, None, None),
            (
                K::Goal,
                TopicAct::SetIssues { issues: vec![] },
                None,
                None,
                None,
            ),
            (
                K::Goal,
                TopicAct::PassOn { read: None },
                Some(reason::NOTHING_TO_PASS),
                Some(reason::NOTHING_TO_PASS),
                Some(reason::NOTHING_TO_PASS),
            ),
        ];
        for (kind, act, asker, asked, bystander) in &table {
            let t = topic(*kind);
            for (who, want) in [("ADA", asker), ("bob", asked), ("dee", bystander)] {
                assert_eq!(
                    act_refusal(&t, act, who),
                    *want,
                    "{kind:?} {} {who}",
                    act.name()
                );
            }
        }
        println!("checked {} acts by three people", table.len());
    }

    #[test]
    fn a_closed_topic_takes_replies_and_a_reworded_agreement_and_nothing_else() {
        let mut t = topic(TopicKind::Agreement);
        t.state = TopicState::Settled;
        let reply = TopicAct::Reply {
            id: Uuid::nil(),
            text: "ok".into(),
        };
        assert_eq!(act_refusal(&t, &reply, "dee"), None);
        assert_eq!(
            act_refusal(
                &t,
                &TopicAct::Reword {
                    from: t.text.clone(),
                    text: "y".into()
                },
                "bob"
            ),
            None
        );
        assert_eq!(
            act_refusal(&t, &TopicAct::Withdraw, "ada"),
            Some(reason::CLOSED)
        );
        t.state = TopicState::Withdrawn;
        assert_eq!(
            act_refusal(
                &t,
                &TopicAct::Reword {
                    from: t.text.clone(),
                    text: "y".into()
                },
                "bob"
            ),
            Some(reason::CLOSED)
        );
    }

    #[test]
    fn nobody_agrees_to_words_that_changed_under_them() {
        let t = topic(TopicKind::Agreement);
        let old = TopicAct::Agree {
            text: "an earlier wording".into(),
        };
        assert_eq!(act_refusal(&t, &old, "bob"), Some(reason::REWORDED));
    }
}
