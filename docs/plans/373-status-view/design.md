# Design: the Status view (#373)

Plan: `docs/plans/373.md`. Decision: ADR 0091 (proposed).

## The job of the view

One question: **what is failing, and where is each piece of work right now?** Today the answer is
spread over three places: the issue list (progress state), a repo's pull requests (checks green or
red) and GitHub (which step failed). The Status view puts one row per piece of work and reads
across: issue, pull request, workflow, step.

Asked on 2026-11-28 and answered by Mattias: "workflow" means GitHub Actions runs; the layout is
one row per issue, in a new Status tab of the panel.

## Where it sits on the map

```mermaid
flowchart LR
  gh[github] -- "workflow runs at a head; jobs with steps (new)" --> srv[rubato-server]
  gh -- "check runs at a head (fallback, as today)" --> srv
  srv -- "Overview: issues, open pull requests, folded checks (as today)" --> web
  srv -- "PullRuns for one pull request (new)" --> web
```

Two seams: `server-github` gains one flow (ADR 0091), `web-server` gains one read. No table, no
companion change, no change to progress.

## 1. What the rows are made of

Everything but the step comes from the overview the page already holds:

| Row part | From | New |
| --- | --- | --- |
| issue, title, progress state | `Overview.issues` not `finished` | no |
| pull requests, draft, head, folded checks | every entry of `Overview.pulls[].pulls[]` whose `issue` is the row's: a stack shows all of them | no |
| pull requests with no open tracked issue | `Overview.pulls[].pulls[]` whose `issue` is absent, not in `issues`, or finished | no |
| workflow, job, step | `GET PULL_RUNS` per pull request | yes |

The rule that keeps a failing pull request from vanishing: **every open pull request in
`Overview.pulls` appears in exactly one row** (Vitest, with a stack of three and a pull request
whose issue is finished).

So the view renders at once from the overview. *Failed* has one source: a pull request's folded
checks are `red`. The mark, the order and the Status tab's count all use it, so they agree and the
count needs no request; a row is failed when any of its pull requests is. The runs only add the
workflow, job and step. How far that can lag: a tracked issue's pull request, one tick (60 s); a
pull request no tracked issue owns, 300 s, and a red result at an unchanged head is not read again
(ADR 0034), so a re-run that passes there still reads red until the head moves. The row then says
what the runs say ("runs passed, checks read red at 14:02"); see A7.

Which rows ask for runs: only pull requests whose folded checks are `red` or `pending`, or not
read yet. A green pull request says "checks green" and asks nothing. Requests go out at most four
at a time. A row asks again when the overview changes its pull request's `head_sha` or checks,
every 20 s while its answer has an unfinished run, and every 300 s otherwise (a re-run at the same
head of a pull request whose checks are not read again), only while the view is on screen
(`document.visibilityState`).

## 2. The read (ADR 0091)

`GET /api/pulls/{owner}/{repo}/{number}/runs`, map-scoped like `PULL`, in the `pulls` slice.

1. `check_repos` refuses another tenant's repository first (`other_tenant`, counted for
   `TenantCrossAccess`). The repo must then be one the map names and the installation covers
   (`known_repo`, as the pull request's view): else 404 `unknown_repo`.
2. The pull request must be in the stored listing (`github_poll::repo_pulls`, which holds tracked
   issues' pull requests too): else 404 `no_pull`, counted with that outcome (a listing cut at
   100 can cause it). Its `head_sha` comes from there, so finding the head costs no call.
3. A cache of its own in `pulls/runs.rs`, not the pull request view's `cache.rs` (fixed 30 s, no
   head in its key; left untouched). Per (tenant, repo, number), one fetch in flight. An entry
   carries its own lifetime, set from the answer (20 s while any run is unfinished, 300 s when
   all are finished), and a token of (head sha, folded checks) from the stored listing and
   `pull_requests`; a different token makes it stale at once. That is what catches a re-run at
   the same head: the folded checks turn pending.
4. The budget gate: a token bucket per tenant, 30 GitHub calls a minute. While it is empty, or
   the installation's rate-limit gauge (already recorded by the poll) shows less than half left,
   the unfinished lifetime is 60 s and a request that needs a read gets the last answer with its
   `read_at`, or 429 `throttled` when there is none. Outcome `throttled`.
5. Fetch, as the installation, under one deadline of 20 s (the request timeout is 30 s, ADR
   0090), past which the answer is 502 `github_failed`, counted and logged like any failure:
   - `actions/runs?head_sha=<sha>&per_page=30` → runs (id, name, status, conclusion, html_url,
     run_attempt, event).
   - for each run that is not `completed` with `success`, `skipped` or `neutral`, at most 3,
     failed ones first, side by side: `actions/runs/{id}/jobs?filter=latest&per_page=30` → jobs
     with steps.
   - the port answers `NotPermitted` only for GitHub's "Resource not accessible by
     integration": then fall back to `check_runs(repo, sha)` and answer with `source: checks`.
     A rate-limit 403 or 429 and any other failure: 502 `github_failed`, no second call.

A run is folded to one `RunPoint`, the place a reader should look. `fold_run` lives in the server
next to `summarize_check_runs`, so GitHub's job shapes stay out of the protocol schema:

- a failed run: its first job with conclusion `failure`, `timed_out` or `cancelled`, and that
  job's first step with such a conclusion; `more_failed` counts its other failed jobs;
- a running run: its first job `in_progress` and that job's step `in_progress`; when no job runs
  yet, the first `queued` job and no step;
- `step_number` of `steps_total` as GitHub numbers them. A job whose steps GitHub has not listed
  yet has no step, and the row says only the job.

## 3. The wire type

In `rubato-protocol::pulls`, route `PULL_RUNS`:

```rust
pub struct PullRuns {
    pub repo: String,
    pub number: u64,
    pub head_sha: String,
    pub source: RunsSource,          // actions | checks
    pub runs: Vec<WorkflowRun>,      // failed, then unfinished, then the rest; by name
    pub cut: bool,                   // a page was full, or more than 3 runs needed their jobs
    pub read_at: DateTime<Utc>,
}
pub struct WorkflowRun {
    pub name: String,                // the workflow's name; the check's name when source is checks
    pub status: String,              // queued | in_progress | completed, as GitHub says
    pub conclusion: Option<String>,
    pub url: String,
    pub attempt: u32,                // 1 unless re-run
    pub at: Option<RunPoint>,
}
pub struct RunPoint {
    pub job: String,
    pub step: Option<String>,
    pub step_number: Option<u32>,
    pub steps_total: Option<u32>,
    pub more_failed: u32,
    pub url: String,                 // the job on GitHub
}
```

Names are cut at 120 characters on the server. No log text, no step list: one point per run.

## 4. Web

A new feature `web/src/features/status/`, a route `{ view: "status" }` at `#/status`, a fifth nav
entry **Status** with the count of failed rows (red badge only when above zero). Its way up is the
issue list, like the other tabs.

An issue or a pull request opened from a row must come back to Status. Today an issue's `from`
knows only the plans boards (`web/src/shared/route.ts`), and a pull request's view goes up to its
repo and sits under Repos. Both routes gain `from: "status"` (`?from=status`), read by
`parentOf` and by the nav's active entry.

A row, at 400 px:

```
✗ #357 Redesign the web UI                 Building
  PR #372 · e2e failed at playwright › Run tests  ↗
● #345 Tenants                             In review
  PR #347 · ci: test, step 4 of 9 "cargo test" · 12 s ago
✓ #322 Context graph                       In review
  PR #344 · checks green
```

- The mark has a text alternative ("failed", "running", "passed", "no checks"); colour is never
  the only signal. Existing badge colours, no new ones.
- The issue opens the issue's view; `PR #n` opens the pull request's view; the workflow link goes
  to the job on GitHub (`rel="noreferrer"`, marked as leaving Rubato).
- An issue with a stack of pull requests has one line per pull request under it.
- Order: failed, running, waiting for checks, passed, then issues with no pull request. Inside a
  group, newest pull request update first.
- More than one failed run on a pull request: the first is written out, the rest fold behind
  "+2 more failed".
- Issues with no pull request fold behind one line, "9 issues with no pull request", open on
  request (the declutter bar of #357).
- Nothing failed and nothing running: no heading, no empty-state sentence above the rows.
- `source: checks`: one line under the rows, once, not per row: "Steps are not readable: the
  GitHub App lacks Actions: read." The rows then read "e2e failed" with no step.
- A row whose runs could not be read says "could not read runs" with the folded checks still
  shown.
- A running step always shows the age of its reading; a finished one only when it is older than
  five minutes or was served throttled.
- No action in the view but navigation. Re-running a workflow is GitHub's.

Outputs of the `rubato-ux` skill (job, path from the scenarios, element audit, checklist,
screenshots at 400 px and at the wide panel size) go in the web pull request's description.

## 5. Tests and fixtures

- Server: `fold_run` cases as a table test that prints how many it checked; one case that must
  fail (`must fail:`) with a run folded to the wrong job.
- Server: `GitHubApi` gains `workflow_runs` and `run_jobs` with default bodies that refuse, so
  only `Octo`, the fake and the local stand-in change. Recorded-response parse tests for both
  pages; handler tests on the fake: failed, running, fallback on 403, unknown repo, another
  tenant's repo, cached second read (the fake's call log shows one read), head moved, a re-run at
  the same head (folded checks turn pending: read again), a rate-limit 403 (failed, no fallback
  call), a hung GitHub (failed at the deadline), the bucket empty (throttled, last answer served).
  The route gets its fixture in `tests/tenant_paths.rs` and its entry in `known_routes`.
- Local stand-in: `RUBATO_DEV_PULLS` entries may carry `runs`, so e2e has a failed and a running
  pull request with no GitHub.
- Web: Vitest for ordering, folding and the fallback line; Playwright for the scenarios in
  `features/status.feature`.

## 6. Caveats

- **Freshness.** A step is at most 20 s old while someone looks. The row shows the age, and a
  hidden tab asks nothing.
- **Cost.** Bounded per tenant at 30 calls a minute, 1 800 an hour, under half of the smallest
  installation limit (5 000); the poll's own calls keep the rest. Ten red or running pull
  requests with two unfinished runs each need 30 calls a round, so at the cap a round takes a
  minute instead of 20 s, and the rows show that age. The cache is shared across viewers, so more
  people cost nothing more. `rubato.pulls.runs_fetches{rubato.outcome=throttled}` shows the cap
  at work.
- **Not only Actions.** A check from another CI has no workflow run. Its result is still in the
  folded checks on the row; its name shows only in the pull request's view. Assumed (A3).
- **Runs on the default branch** are out of scope: the rows are issues and pull requests (A2).
- **Re-runs.** `filter=latest` reads the newest attempt; the row shows "attempt 2".
- **Forks** are not listed (ADR 0034), so not here either.
