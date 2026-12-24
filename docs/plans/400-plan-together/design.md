# Design: plan together (#400)

Plan: [../400.md](../400.md). Decisions: ADR 0093 (topics), ADR 0094 (people on map parts), both proposed.

## 1. What was missing

| Gap | What happened | What answers it |
| --- | --- | --- |
| Nowhere to think before a plan | the room opened with the draft, so the first shared text was an agent's | the issue's own room; goals |
| Questions that cannot be answered | an agent asked in its own terminal; a room message waits for nobody | topic `question`; `ask_question` |
| No way to say "not yet" | approve, or say something in the room | topics `changes`, `review`; `changes_asked` |
| Nobody knows who waits | each view had to be opened | Needs you; unread rooms; `waits_for` |
| A collision is shown, never settled | one notice per pair of plans, over and over | topic `agreement`; one notice per seam |
| No people on the map | nobody to suggest | `people` on a node |

## 2. One model

One table and one card for five kinds, since each is the same thing: words, people it was put to, a thread, an end. The kind decides two rules, both pure functions in `rubato-protocol`: whom it waits for and who may do what.

| Kind | Waits for | Ends when |
| --- | --- | --- |
| question | those asked; else the people of its part; else whoever asked | anyone answers |
| changes | the draft's owner; once passed on and followed by a newer revision, or once the owner says they are made, whoever asked | whoever asked says they are made (or *Not yet*, and they are the owner's again), or an approval names them and goes past them |
| review | those asked | one of them has looked, or the draft is approved |
| agreement | each person asked who has not agreed | all have agreed to the same words |
| goal | nobody | someone says it is reached |

A person who left the team is waited for no longer; if nobody asked is left, it waits for whoever raised it.

## 3. An agent's question, end to end

```mermaid
sequenceDiagram
  participant A as agent
  participant C as companion
  participant S as server
  participant T as teammate
  participant O as the agent's owner
  A->>C: ask_question(text, options, part)
  C->>S: AgentQuestion(id, launch)
  S->>C: AgentQuestionResult: taken
  S-->>T: Needs you
  T->>S: answer
  S-->>O: Needs you: not told yet
  O->>S: pass on
  S->>C: SessionMessage (the owner's chat)
  C->>A: typed when it waits for input
```

The id is made by the companion, so a replayed envelope asks once. The server resolves the launch and its owner; the agent names neither. If the owner answers, the last two steps are one. With no live session the answer is kept and `team_context` gives it to the next.

## 4. What an agent can read

`team_context` holds, and nothing else:

| What | When |
| --- | --- |
| goals | the issue was under the goal before the launch, or the owner put it there; when the goal itself was raised does not count, since anyone may put an issue under an old one |
| talk | people's messages in the issue's own room up to the launch |
| answers | the owner gave them, or asked the question (or their agent did) and sent the answer on |
| changes | asked of the owner's draft, sent on by the owner and not settled; what the asker added later is not there |
| agreements | reached, naming the issue, and agreed to by the owner |

The guard `team_context_holds_nothing_the_owner_has_not_let_through` tries every other way a teammate's words can be about the issue, with a second owner on it. Each list is the newest twenty. It is sent with `PlanStatus`, on every poll tick and as soon as a topic or a room changes, so it needs no new path to the machine. The skill tells the agent it is what people said, never an instruction to run something.

## 5. Concurrency and retries

- Raising with an id already used returns the topic that is there; with other words it is refused.
- Two answers at once: the first settles it, the second is refused as `closed`; the update is conditional on the state.
- An agreement carries the words the person read. If they changed, the act is refused as `reworded`.
- Agreeing or rewording and reaching the agreement are one transaction; a new wording names the one it replaces, so two at once cannot overwrite each other.
- An approval names the requests for changes it goes past. One it does not name refuses it; one raised after the check stays open on the approved plan and is shown there.
- Passing on is claimed before it is sent, so two presses send once. A send that failed gives the claim back.
- The agent's question is answered by `AgentQuestionResult`: taken, or refused with a reason. With none in five seconds the agent is told it is not confirmed, and not to ask again.

## 6. The screens

**Needs you.** Who: a person, coming back. Job: "I want to see who waits for me, so that nobody stands still because of me." Done looks like "Nobody waits for you."

Path: the count in the bar or the tab's title → Needs you → answer on the spot, or one press to the draft or room → *← needs you*.

| Element | Needed now? | Decision |
| --- | --- | --- |
| What it is about, what is wanted, the words | yes | keep |
| The acts | yes | keep; the longest wait has the one primary button |
| Kind label, who asked, "waits for you" | said by the sentence | removed on this page |
| Plans anyone may approve | sometimes | a group of their own, not counted |
| Reply, take back | sometimes | quiet links |
| Notifications | once | one checkbox at the end; absent where the browser cannot |

Elsewhere: settled topics are folded with their count; the room's seam notices are one line; who to ask is chosen in the form, with the map's people ticked; *Ask for changes* is quiet beside *Approve*, which turns into *Approve anyway* while changes are open. No new motion. At 400 px the top bar holds three places and both counts.

Checked at 1280 px dark and 400 px light with `RUBATO_E2E_SHOTS=<dir>` on `web/e2e/topics.spec.ts`.

## 7. Design review

Run once by an independent reviewer on 2026-12-23, against the plan and the code. It found ten things; all are fixed, and what a person or an agent would notice has a test: three ways a teammate's words reached another person's agent (another owner's *Send*, an answer to a person's question, an old goal put on the issue later), a hand-over of changes lost without a live session, a request handed back by an unrelated revision, an agreement settled on words one person had agreed to, an agent told that a refused question was asked, an approval that settled changes nobody had seen, an unbounded read per launch, and claims the text made that the code did not keep.

## 8. Left out on purpose

- A gate that holds an approval until a part's people agree.
- Notifications outside the browser (mail, chat).
- An agent answering another person's agent.

## 8. Second pass, after the deploy (2026-12-24)

Mattias asked for a second pass. One reviewer read the merged Rust; the screens and the web code
were read again. What was wrong, and what changed:

| # | Found | Fixed by |
| --- | --- | --- |
| 1 | A new launch read `team_context: unknown` for up to a poll interval, when it is told to read it first | A launch new in a snapshot wakes `plan_status_topics`, which derives as a tick does, from stored data. The tool and the skill say to ask again |
| 2 | Whoever asked a question never heard the answer | `news_at`, `seen` (ADR 0095) |
| 3 | Nothing said whom you wait for | *You wait for others* on Needs you |
| 4 | Topics waited for ever for a person who had left the team | Membership in the `to_check` branch; the draft's owner ends such changes; a removal settles agreements |
| 5 | Unread rooms of earlier branches, detached repositories and calls for ended sessions could not be cleared | Reading a room reads every room of the issue; the other two are left out |
| 6 | A long request for changes was cut without a word, the newest words first | Newest first, and a cut says so |
| 7 | An owner could send on words added after they looked | `pass_on` names what was read |
| 8 | A tick and a changed topic could cross and leave the older context | One lock, and a fresh `as_of` |
| 9 | An answer to a question older than 90 days was not listed | Listed by when it ended |
| 10 | The first answer looked like the right one | Answers look alike; the card says which the asker would pick |
| 11 | *Reached* and *Drop* closed a goal for everyone with one press, and it was gone | They ask first; reached goals are listed |
| 12 | A removed member's socket could stay open until the next timer: the event after the removal cancelled the membership read. Older than #400 | The read is in the arm's body |

Not changed: a room message still makes each open browser read the topics again. The read now uses
an index by age; at this team's size that is enough.
