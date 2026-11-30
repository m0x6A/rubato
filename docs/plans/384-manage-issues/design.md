# Design: manage issues from Rubato (#384)

Plan: `docs/plans/384.md`. Decision: ADR 0092 (proposed).

## The job

One question per issue: **what is this, and is it still wanted?** Today Rubato answers neither: it
shows a title, and closing an issue nobody wants means a trip to GitHub. This change lets a person
read an issue where they triage it and act on it as themselves.

Asked on 2026-11-30 and answered by Mattias:

| # | Question | Answer |
| --- | --- | --- |
| Q1 | What "delete" does | close as not planned, and take the issue out of Rubato's working views |
| Q2 | Who GitHub shows as acting | the person |
| Q3 | How much of the issue to show | body and labels; comments stay on GitHub |
| Q4 | Which edits | title, body, labels, a comment |

## Where it sits on the map

```mermaid
flowchart LR
  web -- "GET an issue; PATCH a change; POST a comment (new)" --> srv[rubato-server]
  srv -- "IssueDetail with the offer (new)" --> web
  gh[github] -- "issue detail, repo labels, the person's permission (new)" --> srv
  srv -- "as the person: PATCH issue, POST comment (new)" --> gh
  srv -- "Changed: fetch the overview again (as today)" --> web
```

Two seams, `web-server` and `server-github`, each gains a read and a write. One table. No
companion change, no change to the progress model: a closed issue is already *finished* when no
agent works on it (`is_finished`, `crates/rubato-protocol/src/progress.rs`).

## 1. Reading an issue

`GET /api/t/{tenant}/w/{ws}/issues/{owner}/{repo}/{number}` answers `IssueDetail`:

```text
IssueDetail { issue, title, body, state: open|closed, state_reason?, labels[], author, url,
              updated_at, repo_labels[], offer: ChangeOffer { can_change, why_not? } }
```

The server reads the issue and the repository's labels as the installation, and the person's
permission with their token (`repo_as`, as the pull request view does). Nothing is stored. A number
that is a pull request answers `no_issue`. The labels are one page of 100. The three reads run
under one 10 s deadline, so a slow GitHub ends as `github_failed` and not as the limits layer's
bare 504. A label's colour is used only when it is six hex digits. The body is untrusted Markdown and is rendered by
`shared/Markdown.tsx` under ADR 0079's rules, as a pull request's description is.

No cache in the first cut: the read happens when a person opens the Description part, two installation
calls and one person call. If it shows on the rate limit, the pull request view's short cache is
the pattern to copy.

## 2. The offer and the refusal rule

One pure function in `rubato-protocol`, used for the view's `offer` and again on every write, as
`merge_refusal` is:

```text
change_refusal(facts: IssueFacts, person: Option<PersonFacts>, ask: Option<ChangeAsk>) -> Option<reason>
```

First match wins:

| Reason | When |
| --- | --- |
| `needs_github_authorization` | no token is stored for the person |
| `no_permission` | the person's permission does not cover what is asked (below) |
| `invalid` | a title that is empty or too long, a body or comment over the limit, a label the repo does not have, an empty change |
| `changed_since` | the title, body or labels are being changed and `updated_at` is not the one the person saw |

What each change needs, after GitHub's own rules, read from the `permissions` of the repository
as the person (`push`, `triage`) and the issue's author:

| Change | Needs |
| --- | --- |
| close, reopen, remove | triage or push, or the person wrote the issue |
| title, body | push, or the person wrote the issue |
| labels | triage or push |
| comment | a stored token; GitHub decides the rest |

Labels are checked by Rubato because GitHub does not refuse them: it answers 200 and drops the
labels of a caller who may not set them. The author is compared by login without regard to case;
an issue Rubato created is written by the App, so its creator is not its author. The view's offer
says what the person may do per kind (`state`, `text`, `labels`), so the menu and the form turn
off only what is refused.

Closing and reopening do not check `updated_at`: they overwrite nobody's work, and a second close
is harmless. Labels do, because the request carries the whole set. The check has second precision
and a gap between the read and the write (GitHub has no conditional update of an issue): two edits
inside it end with the later one. Save is disabled while a request is out, so a double click is
one request.

## 3. Changing an issue

`PATCH …/issues/{owner}/{repo}/{number}` with

```text
IssueChange { base_updated_at, title?, body?, labels?, state?: open|completed|not_planned, leave_rubato }
```

Steps, after the pattern of `pulls/merge.rs`: known repo, token, fresh read, `change_refusal`, one
`PATCH` to GitHub as the person (no retry, 10 s). The fresh read runs under a 10 s deadline, and
the route is on the limits layer's long-running list, as merge is, so the request is not cut off
between GitHub's answer and Rubato's own writes. The answer is the new `IssueDetail`, made from
what GitHub answered.

The lists follow through the poll, not around it. `issues` writes nothing into `issue_meta` or
`open_issues`: both are `github_poll`'s, and a close written there would make `read_meta` answer
*settled* and skip the one last full pass ADR 0023 promises (the comments and the pull request
posted just before the close). Instead `github_poll` gains one root function, `read_soon`, that asks the poll loop for a fast
tick now: two seconds after the change, and at most one such tick every 10 s, so a burst of
changes costs one tick. With webhooks on nothing is asked: GitHub's own delivery brings the change
(ADR 0074), and an extra tick would count as a change no delivery brought. The poll sees the close
itself, gives the issue its last pass, and tells the browsers. Until that tick the issue view
shows GitHub's answer and the lists show the issue as it was.

No at-most-once record: the request names values, not deltas, so a second send lands on the same
issue. An outcome Rubato did not see (timeout) answers `github_failed` with "it may have gone
through"; the person looks again and the read shows the truth.

**Remove** is `state: not_planned` with `leave_rubato: true`. After GitHub accepts the close, the
server deletes, through new root functions of `pins` and `queue`:

- the issue's pins in **every workspace of the tenant** (scoped by `tenant_id`; never another
  tenant's). Its `map_line_pins` rows stay, so a `Map:` line does not pin it again (ADR 0026);
- the entries for the issue in the queues of **the person's own companions**, each lane renumbered.
  Another person's entry stays: only a queue's owner removes from it (ADR 0020). It shows in their
  lane as any queued issue that was closed on GitHub does today.

If the close is refused, nothing in Rubato changes. If the close is accepted and a delete fails,
the answer says the issue is closed and still pinned, and Remove stays in the menu for a closed
issue that has pins, so the person can finish it. What stays: plans, drafts, launches, session
logs, rooms. So:

- an issue nobody worked on is gone from Open and Not pinned, and is in no list;
- an issue with a plan or a launch moves to Done, shown as closed.

Reopen sets `state: open`; it does not pin the issue again.

## 4. Commenting

`POST …/issues/{owner}/{repo}/{number}/comments` with `IssueComment { request_id, body }`, sent
with `comment_as` (the call of ADR 0055). A comment is not idempotent, so it is recorded:

```text
issue_comments_sent (tenant_id, request_id, repo, number, login, state: opening|posted, comment_url, at)
  key (tenant_id, request_id)
```

The row is claimed before anything is sent, as a merge is: insert `opening`, and only the request
that inserted it posts. A request that finds a row answers it when its login, repo and number are
the same, and is refused as `invalid` when they differ. A refusal forgets the row. An unknown
outcome leaves it `opening` and answers "it may have been posted; look on GitHub": Rubato does not
read comments back to settle it, and never sends that id again. Rows older than a day are pruned
on the full pass; an id that old may post again, which a tab left open overnight could do.
Migration `0039_issue_comments_sent.sql`; rolling back drops the table.

## 5. The poll gap this uncovers

`github_poll/poll.rs` treats an issue GitHub no longer has (404) as still active and asks again
every tick. With close and remove in Rubato this is no more likely, but an issue transferred or
deleted on GitHub is the same case, so the slice that owns it is fixed here. Marking it closed
would not do: a just-closed issue gets a last full pass, whose comments read fails on a missing
issue, so the pass would be tried again every tick. The poll gains a third answer, *gone*: the real client
answers a 404 or a 410 (a deleted issue) with the state `gone`, and the issue is kept as closed
with the title it had, with no last pass, logged once at info. A stand-in that simply does not
know an issue (the local one has none of its own) still answers nothing and is read as before.
What GitHub answers for a transferred issue (a redirect the client follows, or a 404) was not
checked against the live API; either ends in the right place, the new issue or *gone*.

## 6. The screens

Follows `.claude/skills/rubato-ux`. Who: a team member triaging. Job: read, then keep, close or fix.

- **Description part** (a new part of an issue, after Overview): description as
  Markdown, labels, author, when it last changed. States: reading (`aria-busy`), failed with Try
  again, no description ("No description."). Below, folded: *Comment as yourself*.
- **The header's menu** `Issue ▾` (the shared `Menu`), beside the one next step and never a second
  primary action: Edit…, Close, Reopen (when closed), Remove…. When the offer is off, the entries
  that the person may not use are disabled and the reason shows once under the menu.
- **Remove…** asks inline with the shared `Confirm`: "Closes it on GitHub as not planned and
  unpins it here. Reopen brings it back." — `Remove #384` / `Keep it`.
- **Edit…** opens the Description part as a form: title, description, labels as checkboxes from the
  repo's labels; Save, Cancel. `changed_since` says "Someone changed it since you looked." with
  Look again, which reads the issue and keeps the person's text beside it.
- **Not pinned rows** get a Close menu: as done, or as not planned. No Remove there: an issue
  nobody pinned has nothing in Rubato to take away, and either close is undone by reopening on
  GitHub. That list is where triage happens. Open rows keep Pin and Queue; they lead to the issue.

An issue in Not pinned is not in the overview's issue list today, so the issue view may not open
for it. If it cannot without a larger change, those rows keep their GitHub link for reading and
get the menu only; that is noted in the plan as A3.

## 7. What can go wrong

| Failure | What the person sees | What we see |
| --- | --- | --- |
| No token, or it was revoked | actions off: "Log in again to act on GitHub" | `rubato.web.rejected{reason=needs_github_authorization}` |
| GitHub refuses (403, 410, 422) | its message, nothing changed in Rubato | `rubato.issues.changed{outcome=refused}`, log `issue change refused` |
| GitHub hangs | "It may have gone through. Look again." after 10 s | `outcome=unknown`, span `rubato.github.call` with the error |
| Close accepted, unpin fails | the issue is closed; pins remain; the answer says so, and Remove is still offered | log `issue removed, pins kept` with the error; `outcome=partial` |
| Labels changed on GitHub since the read | refused with `changed_since`; nobody's label is dropped | `rubato.web.rejected{reason=changed_since}` |
| Two people edit at once | the second is refused with `changed_since` | `rubato.web.rejected{reason=changed_since}` |
| Another tenant's repo in the path | 404 `other_tenant` | `TenantCrossAccess` (exists) |

## 8. Order of work

Five pull requests, stacked: this note with the ADR and the map; the read; close, reopen and
remove; edit; comment. Each is usable on its own, and the read ships before any write.
