# 0091. Read a pull request's workflow runs and their steps on demand

- **Status:** proposed
- **Date:** 2026-11-28
- **Decided by:** agent (Claude Code, claude-fable-5-2, issue #373) — proposed; a human accepts
- **Seam:** server-github
- **Issue:** m0x6A/rubato#373

## Context

Issue #373 asks for one view of every open issue with its pull request and its workflow status:
what failed, and which step a run is on. Rubato reads check runs today (ADR 0023, ADR 0034): a
name, a status and a conclusion per job. A check run does not say which workflow it belongs to nor
which step failed or is running. GitHub's Actions API does, and it needs the *Actions: read*
permission, which the Rubato App does not ask for (`docs/QUICKSTART.md`). Design:
`docs/plans/373-status-view/design.md`.

## Decision

For an open pull request of a repo the map names and the installation covers, the server reads the
workflow runs at the pull request's head (`GET /repos/{o}/{r}/actions/runs?head_sha=…`, one page of
30) and, for each run that is not a finished success, its jobs with their steps
(`GET …/actions/runs/{id}/jobs?filter=latest`, one page of 30), at most 3 such runs per pull
request, failed ones first, read side by side under one deadline of 20 s. It does so only when someone asks for that pull request's runs, as the installation, and
keeps the answer in memory per (tenant, repo, number), with one fetch in flight per pull request:
20 s while a run at the head is unfinished, 300 s once all are finished, and no longer valid when
the stored listing's head sha or folded checks differ from those it was read at (a re-run at the
same head turns the folded checks to pending). Each tenant may spend at most 30 GitHub calls a
minute on these reads; past that, and while the installation's rate limit has less than half
left, an unfinished answer is kept for 60 s instead of 20 and a request that would need a read
gets the last answer with its age, or `throttled` when there is none. Nothing is stored in the database and nothing is read on the poll tick. The App's
documented permissions gain *Actions: read*. When GitHub refuses the runs call with "Resource not accessible by integration" (the port's
typed `NotPermitted`; a rate-limit 403 or 429 is a failure, not this), the server answers from the check runs at the head instead
(`Checks: read`, as the pull request's view does) and says that steps were not readable; that is an
answer, not an error. A workflow run is a fact shown beside an issue; it is never an input to
progress, which keeps reading the folded checks. Budget: per pull request asked for, 1 call plus 1
per unfinished or failed run (at most 4), at most every 20 s while someone looks and a run is
unfinished, else every 300 s; per tenant never more than 30 calls a minute (1 800 an hour, under
half of the smallest installation limit of 5 000); nothing while nobody looks.

## Alternatives considered

- **Read runs on the poll tick and store them**: the step a run is on would be up to a tick old for everyone, at 1 to 4 calls per open pull request per minute whether or not anyone looks; ADR 0034 already chose "budget scales with people looking" for a pull request's detail.
- **Take steps from the `workflow_job` webhook**: webhooks are optional (ADR 0074) and off on the team's host; job events carry steps only on completion.
- **Stay with check runs**: no new permission, but no workflow name, no step, and "what step we're on" cannot be answered.
- **Fetch the job log**: the failing output itself; larger, slower, and more than the view needs. The row links to the run on GitHub.

## Consequences

The Status view can name the workflow, job and step that failed or is running, with the age of the
reading. An App registered before this needs *Actions: read* added, and GitHub then asks the
installation's owner to approve it; until then the view works at the level of check names and says
why. A step reading is at most 20 s old while someone looks, and absent when nobody does: no alert
can be built on it, and none is. Runs past the first page of 30, jobs past 30 and unfinished or
failed runs past 3 are counted as cut, not read. O-row: `server-github`
(`rubato.github.calls{rubato.github.endpoint=actions_runs|actions_jobs}` on the "GitHub calls by
endpoint" panel, `rubato.pulls.runs_fetches{rubato.outcome}`, where `throttled` is the cap at work).

## Supersedes

None. Extends ADR 0034's on-demand reads with one more.
