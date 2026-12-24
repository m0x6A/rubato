# 0095. What came back on a topic is news to whoever raised it, until they have seen it

- **Status:** accepted
- **Date:** 2026-12-24
- **Decided by:** drafted by agent (Claude Code, claude-opus-5-6, issue #400), in the second pass Mattias Jonsson asked for on 2026-12-24; accepted by Mattias Jonsson (m0x6A) in the Claude Code session 2026-12-24 ("Fix all", in answer to a question that named accepting it)
- **Seam:** web-server
- **Issue:** m0x6A/rubato#400

## Context

ADR 0093 says whom a topic waits for. It says nothing to the person who raised it: a teammate's
answer, a reply that asks what was meant, or a finished look sat in its place until that person
happened to open it. Only an agent's answer was brought to anyone.

## Decision

- `Topic.news_at` is the time of the newest reply or outcome by someone else that whoever raised
  the topic has not seen. It is derived on every read (`topic::news_at`), as `waits_for` is.
- The one stored fact is `topics.seen_at`: how far that person has read. The act `seen` moves it up
  to the `news_at` they were shown, so something newer stays news. Any other act of theirs on the
  topic counts as having read what was there.
- *Needs you* shows such news to that person and counts it, as it counts unread rooms. What they
  raised that waits for others is there too, folded and not counted.
- `pass_on` for changes names the newest addition the owner has read and is refused when there is
  more, so an owner sends their agent only words they have seen. ADR 0093's rule stays: nothing
  reaches an agent unless its owner sends it.
- Changes whose asker has left the team are the draft owner's to end, and an agreement that waited
  only for a person who left is reached when they are removed.

## Consequences

- One more column and one more act; no new flow to a companion or an agent.
- Only whoever raised a topic hears of replies. Others who replied do not; the room is for talk.

## Alternatives considered

- A read mark per person and topic: more rows and writes, for people nobody is keeping waiting.
- Marking it read when the topic's place is opened: an answer scrolled past would be lost.

## Supersedes

None. Adds to ADR 0093.
