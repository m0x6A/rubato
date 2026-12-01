# 0092. Change an issue from Rubato as the person; "remove" closes it as not planned

- **Status:** accepted
- **Date:** 2026-11-30
- **Decided by:** drafted by agent (Claude Code, claude-fable-5-2, issue #384); choices Q1–Q4 answered by Mattias Jonsson 2026-11-30 in the planning session; accepted by Mattias Jonsson (m0x6A) in the Claude Code session 2026-12-01
- **Seam:** server-github, web-server
- **Issue:** m0x6A/rubato#384

## Context

Issue #384 asks that issues can be managed from Rubato: read, closed, deleted "etc". Today Rubato
reads an issue's title and state and creates issues as the App (ADR 0025); the GitHub port has no
call that changes an issue, and the web shows no description or labels. ADR 0030 keeps each
person's GitHub App user-to-server token and lists the writes made with it: the link comment
(ADR 0055) and a pull request merge (ADR 0033). The App already has Issues read and write
(ADR 0025, `docs/QUICKSTART.md`), so no permission changes. Design:
`docs/plans/384-manage-issues/design.md`.

GitHub deletes an issue only through the GraphQL mutation `deleteIssue`, for a repository admin,
and it cannot be undone. Rubato makes no GraphQL call; ADR 0008 and ADR 0034 keep GraphQL for
Projects v2.

## Decision

Two more writes are made with the person's token, from a new server slice `issues`, each on a
request that person made in the browser:

- `PATCH /repos/{o}/{r}/issues/{n}`: title, body, labels, and state with its reason
  (`open`; `closed` as `completed` or `not_planned`).
- `POST /repos/{o}/{r}/issues/{n}/comments`: a comment, with the call ADR 0055 already uses.

Retries are off and each call times out after 10 s, as for a merge. Before anything is sent Rubato
reads the issue again as the installation and refuses when the person has no stored token; their
permission does not cover the change (closing and reopening: triage or push on the repository, or
they wrote the issue; title and body: push, or they wrote the issue; labels: triage or push); the
number is a pull request; or the title, body or labels are being changed and the issue's
`updated_at` is not the one the person saw (`changed_since`). The refusal rule is one pure function in `rubato-protocol`, used by the view's
offer and by the request. GitHub's own refusal is reported as `github_refused` with its message.
A change is a set of fields to a value, so sending it twice ends in the same issue; it needs no
record. A comment does: it is posted at most once per `request_id`, claimed before it is sent in
a table `issue_comments_sent` owned by `issues`. Rubato does not write the issue's new state
into what the poll keeps: it asks the poll for a tick now (at most one every 10 s; with webhooks on, GitHub's own
delivery brings the change, ADR 0074), so a closed issue still gets its one last full pass
(ADR 0023).

**Remove** is Rubato's word for getting rid of an issue: it closes the issue on GitHub as
`not_planned` and then deletes the issue's pins in every workspace of the tenant, and the entries
for it in the queues of the person's own companions. Another person's queue entry is theirs to
remove (ADR 0020) and stays. Nothing is deleted on GitHub, and reopening the issue undoes it
there; the pin is made again by hand, since a `Map:` line is applied once (ADR 0026). Plans,
drafts, launches and rooms of the issue are kept, so an issue that had work still shows under
Done.

To read an issue, the server fetches it on demand as the installation: body, labels, author, state
and reason, `updated_at`, and the repository's labels. Nothing of it is stored; comments are not
read and stay on GitHub behind the link.

On acceptance, ADR 0030's status becomes "accepted; v0 write list extended by 0033, 0055, 0092".

## Alternatives considered

- **Delete on GitHub with `deleteIssue`** (Q1): irreversible, admin only, Rubato's first GraphQL
  call against ADR 0008 and 0034, and every row Rubato holds for the issue would need a purge. A
  mistake could not be taken back; closing as not planned can.
- **Both remove and a real delete for admins** (Q1): two words for nearly one act in the same
  menu, and the cost of the first alternative.
- **Change issues as the App** (Q2): anyone in the tenant could close any issue whatever their
  access to the repository, and GitHub's timeline would name the App, not the person.
- **Show the comment thread** (Q3): a second copy of GitHub's conversation to keep fresh; the plan
  room is where Rubato's talk happens.
- **Store the body with the poll**: the listing already carries it, but it would be kept for
  every open issue to serve the few that are opened, and edits need a fresh read anyway.

## Consequences

The stored token now changes and closes issues and comments on them, within the person's own
permissions: a leaked database plus key can do that as every person with a stored token
(ADR 0030's exposure, now covering issues). Changing an issue stays a person's act: nothing is
sent without a click, and no agent is given the token or a tool for it. A person who may not act
on GitHub sees the actions off with the reason. Closing an issue while an agent works on it does
not stop the agent; the issue shows closed with its session, as an issue closed on GitHub does
today (ADR 0023). A removed issue that is reopened is not pinned again by its `Map:` line.
The check on `updated_at` has second precision and a gap between Rubato's read and its write, as
GitHub offers no conditional update of an issue: two edits inside it end with the later one. O-rows: `server-github` (`rubato.github.calls{rubato.github.endpoint=issue_detail|repo_labels|update_issue}`,
counter `rubato.issues.changed{rubato.issue.action, rubato.outcome}`), `web-server`
(`rubato.web.rejected{rubato.route=/api/issues/{owner}/{repo}/{number}}`).

## Supersedes

The list of writes as the person in 0030, as extended by 0033 and 0055. The rest of each stands.
