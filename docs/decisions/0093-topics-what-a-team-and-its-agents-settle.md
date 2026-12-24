# 0093. Keep what a team and its agents have to settle as topics, each with whom it waits for and how it ended

- **Status:** accepted
- **Date:** 2026-12-23
- **Decided by:** drafted by agent (Claude Code, claude-opus-5-6, issue #400); go-ahead to build given by Mattias Jonsson in the session 2026-12-23 ("Fix all with our best effort"); accepted by Mattias Jonsson (m0x6A) in the Claude Code session 2026-12-24 ("All is ok. Merge")
- **Seam:** web-server, companion-server, companion-mcp
- **Issue:** m0x6A/rubato#400

## Context

Rubato shows plans well, but the planning happens elsewhere: an agent drafts alone and the team
reads at the end. A room exists only once a plan does (ADR 0057), an agent can put a question only
into its own terminal, the only answer to a draft is approval, a collision on a seam is shown and
never settled, and nothing says who is waiting for whom. Design:
`docs/plans/400-plan-together/design.md`.

## Decision

A **topic** is one thing people, or a person and an agent, have to settle. It has a kind
(`question`, `changes` to a draft, `review` of a draft, `agreement` on a seam, `goal` over several
issues), a text, replies, the people it was put to, and an outcome with who gave it. Whom it waits
for is derived on every read by one function in `rubato-protocol` (`waits_for`), never stored. No
topic is an input to progress.

- **People** raise and act on topics as themselves, on `GET`/`POST /topics` and
  `POST /topics/{id}` of a workspace. Any member may answer a question. Changes wait for the
  draft's owner until they are passed on and a newer revision follows, or the owner says they are
  made; then for whoever asked, who alone settles them or says *Not yet*. An agreement is reached when everyone asked has agreed to the same
  words, and a new wording asks everyone again.
- **An agent** may raise a question with `ask_question` and read what was settled with
  `team_context`, both on its companion's MCP server (ADR 0071). It can answer, agree, approve and
  settle nothing. It has at most five open questions per launch, and is told when the server did
  not take one (`AgentQuestionResult`).
- **Nothing reaches an agent unless its owner sends it** (ADR 0050, ADR 0057). An answer by the
  agent's owner to its question is sent to the session as it is given; anybody else's, and changes
  asked of the draft, wait for the owner to press *Send*. They go as the owner's own chat message
  (ADR 0051), or, with no live session, are kept for the next one's `team_context`. That holds
  only what the owner started the session on (goals the issue was under and the issue room's talk,
  both from before the launch), said, added, agreed to or sent. One owner's *Send* speaks for
  their own agent, not for another person's on the same issue.
- **Approval** in Rubato (ADR 0054) is refused as `changes_asked` while a request for changes on
  the draft is open that the approver did not name (`over_changes`); the approval settles those it
  names. It stays one person's act.
- **An issue has a room from the start**, under the branch `""`. Its messages show first in the
  plan's room. It has no agents and no voice. This widens ADR 0057's "a plan has a room".
- **One seam notice per room and seam**, not one per pair of plans, as ADR 0057 had it.
- **How far each person has read a room** is stored (`room_reads`), so that what is unread is the
  same in every browser.

## Alternatives considered

- **GitHub issue comments and review threads**: a draft is not on GitHub before approval
  (ADR 0053), and ADR 0056 moved planning talk off the issue on purpose.
- **Messages in the room with a "question" mark**: nothing says who should answer or that it
  ended, and an agreement needs one wording, not a thread.
- **Send every answer straight to the agent that asked**: one person's words would steer another
  person's agent, which ADR 0050 forbids.
- **A blocking gate on open changes or on an unsettled seam**: v0 shows, it does not block. An
  approver can go past, knowingly.

## Consequences

Planning can be followed, answered and settled in Rubato, and an agent that starts late reads what
was settled. A question can now stand unanswered while its session looks calm: alert
`AgentQuestionWaiting` fires after four hours, and the O-rows of `web-server` and
`companion-server` name the panels. An older companion never announces `topics`, gets no
`team_context` and offers no `ask_question`; an older server is never sent an `AgentQuestion`.

## Supersedes

None. Amends ADR 0057 in three points: the room before a plan; one notice per seam; and what
people wrote in the issue's own room before a session was launched is readable by that session
(`team_context`), though nobody called it in. ADR 0057 keeps a plan's room from an agent until it
is called in, and that stands.
