import { act, configure, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { OpenPull, PullRuns, WorkflowRun } from "../../protocol.ts";
import { issue, minutesAgo, overview } from "../../../test/fixtures.ts";
import { runLine } from "./line.ts";
import { asksForRuns, failedCount, statusRows } from "./rows.ts";
import { ASK_FINISHED_MS, ASK_UNFINISHED_MS, AT_ONCE, askAgainAfter } from "./useRuns.ts";
import { StatusView } from "./index.ts";

afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
});
configure({ asyncUtilTimeout: 5000 });

const REPO = "m0x6A/rubato";
const json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });

const pull = (n: number, extra: Partial<OpenPull> = {}): OpenPull => ({ repo: REPO, number: n, title: `Pull ${n}`, author: "ann", branch: `feature/${n}`, base: "main", draft: false, head_sha: `h${n}`, updated_at: minutesAgo(n), url: `https://github.com/${REPO}/pull/${n}`, ...extra });
const of = (issueNumber: number): Partial<OpenPull> => ({ issue: { repo: REPO, number: issueNumber }, branch: `issue/${issueNumber}-x` });

const run = (name: string, status: string, conclusion: string | null, at?: WorkflowRun["at"]): WorkflowRun => ({ name, status, ...(conclusion ? { conclusion } : {}), url: `https://github.com/${REPO}/actions/runs/${name}`, attempt: 1, ...(at ? { at } : {}) });
const runsOf = (p: OpenPull, runs: WorkflowRun[], extra: Partial<PullRuns> = {}): PullRuns => ({ repo: p.repo, number: p.number, head_sha: p.head_sha, source: "actions", runs, cut: false, read_at: new Date().toISOString(), ...extra });

/** Answers `…/pulls/<repo>/<n>/runs` from `answers`, and counts the requests per pull request. */
function serve(answers: Record<number, PullRuns | number>) {
  const asked: number[] = [];
  vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
    const m = /\/pulls\/[^/]+\/[^/]+\/(\d+)\/runs/.exec(String(input));
    if (!m) {
      return json({}, 404);
    }
    const n = Number(m[1]);
    asked.push(n);
    const a = answers[n];
    return typeof a === "number" || a === undefined ? json({ reason: "github_failed" }, a ?? 502) : json(a);
  });
  return asked;
}

describe("status rows (issue #373)", () => {
  it("puts every open pull request in exactly one row, a stack under its issue", () => {
    const ov = overview({
      issues: [issue(10, "web"), issue(11, "web"), issue(12, "web", { progress: { issue: { repo: REPO, number: 12 }, state: "done", last_seen: minutesAgo(1) } })],
      pulls: [
        {
          repo: REPO,
          truncated: false,
          pulls: [pull(1, { ...of(10), checks: "green" }), pull(2, { ...of(10), checks: "red" }), pull(3, { ...of(10), checks: "pending" }), pull(4, { ...of(12), checks: "green" }), pull(5, { checks: "pending" }), pull(6, { ...of(99) })],
        },
      ],
    });
    const { rows, withoutPull } = statusRows(ov);
    const placed = rows.flatMap((r) => r.pulls.map((p) => p.number)).sort();
    expect(placed).toEqual([1, 2, 3, 4, 5, 6]);
    const ten = rows.find((r) => r.issue?.issue.number === 10);
    // The worst of a stack first, and the row is as bad as its worst.
    expect(ten?.pulls.map((p) => p.number)).toEqual([2, 3, 1]);
    expect(ten?.mark).toBe("failed");
    // #12 is finished: its pull request is a row of its own, as is one whose issue is not tracked.
    expect(rows.filter((r) => r.issue === null).map((r) => r.pulls[0]?.number).sort()).toEqual([4, 5, 6]);
    expect(withoutPull.map((i) => i.issue.number)).toEqual([11]);
    // Failed, running, waiting, passed.
    expect(rows.map((r) => r.mark)).toEqual(["failed", "running", "waiting", "passed"]);
    expect(failedCount(ov)).toBe(1);
  });

  it("asks for the runs of everything but a pull request that passed", () => {
    expect([pull(1, { checks: "red" }), pull(2, { checks: "pending" }), pull(3), pull(4, { checks: "green" }), pull(5, { checks: "none" })].map(asksForRuns)).toEqual([true, true, true, false, false]);
  });
});

describe("a pull request's line", () => {
  const p = pull(7, { checks: "red" });

  it("names the job and step a run failed at, and counts the other failures", () => {
    const line = runLine(
      p,
      runsOf(p, [
        run("e2e", "completed", "failure", { job: "playwright", step: "Run tests", step_number: 4, steps_total: 6, more_failed: 1, url: "https://github.com/job/1" }),
        run("lint", "completed", "timed_out"),
        run("ci", "in_progress", null),
      ]),
    );
    expect(line).toEqual({ text: "e2e failed at playwright › Run tests", href: "https://github.com/job/1", moreFailed: 2, running: false, plain: false });
  });

  it("says which step a running run is on", () => {
    const q = pull(8, { checks: "pending" });
    const line = runLine(q, runsOf(q, [run("ci", "in_progress", null, { job: "test", step: "cargo test", step_number: 4, steps_total: 9, more_failed: 0, url: "https://github.com/job/2" }), run("lint", "completed", "success")]));
    expect(line).toEqual({ text: "ci: test, step 4 of 9 cargo test", href: "https://github.com/job/2", moreFailed: 0, running: true, plain: false });
    // A job whose steps are not listed yet, and a run whose jobs were not read.
    expect(runLine(q, runsOf(q, [run("ci", "in_progress", null, { job: "test", more_failed: 0, url: "" })])).text).toBe("ci: test");
    expect(runLine(q, runsOf(q, [run("ci", "queued", null)])).text).toBe("ci waiting to start");
  });

  it("falls back to the folded checks, and says so when the runs disagree", () => {
    expect(runLine(p, null)).toMatchObject({ text: "checks red", plain: true });
    expect(runLine(pull(9), null).text).toBe("checks not read yet");
    expect(runLine(pull(9, { checks: "none" }), null).text).toBe("no checks");
    // An answer for an older head says nothing about this one.
    expect(runLine(p, runsOf(p, [run("e2e", "completed", "failure")], { head_sha: "older" })).text).toBe("checks red");
    // Red checks, and every workflow run passed: another CI, or checks not read again (ADR 0034).
    expect(runLine(p, runsOf(p, [run("ci", "completed", "success")]))).toMatchObject({ text: "workflow runs passed", plain: false });
    // With the checks source a failed check has a name and no step.
    expect(runLine(p, runsOf(p, [run("playwright", "completed", "failure")], { source: "checks" })).text).toBe("playwright failed");
  });

  it("asks again sooner while a run is unfinished", () => {
    expect(askAgainAfter({ runs: runsOf(p, [run("ci", "in_progress", null)]), failed: false })).toBe(ASK_UNFINISHED_MS);
    expect(askAgainAfter({ runs: runsOf(p, [run("ci", "completed", "failure")]), failed: false })).toBe(ASK_FINISHED_MS);
  });
});

describe("StatusView", () => {
  const ov = () =>
    overview({
      issues: [issue(10, "web", { title: "Tenants" }), issue(11, "web", { title: "No pull yet" }), issue(12, "web", { title: "Graph" })],
      pulls: [{ repo: REPO, truncated: false, pulls: [pull(1, { ...of(12), checks: "green" }), pull(2, { ...of(10), checks: "red" }), pull(3, { checks: "pending", title: "A loose one" })] }],
    });

  it("shows failed first with its step, running with its step and age, and folds issues with no pull request", async () => {
    const p2 = pull(2, { checks: "red" });
    const p3 = pull(3, { checks: "pending" });
    const asked = serve({
      2: runsOf(p2, [run("e2e", "completed", "failure", { job: "playwright", step: "Run tests", step_number: 2, steps_total: 2, more_failed: 0, url: "https://github.com/job/30" })]),
      3: runsOf(p3, [run("ci", "in_progress", null, { job: "test", step: "cargo test", step_number: 4, steps_total: 9, more_failed: 0, url: "https://github.com/job/20" })]),
    });
    const onOpenIssue = vi.fn();
    const onOpenPull = vi.fn();
    render(<StatusView overview={ov()} onOpenIssue={onOpenIssue} onOpenPull={onOpenPull} />);
    const rows = [...screen.getByTestId("status-rows").querySelectorAll("tbody")];
    expect(rows.map((r) => r.getAttribute("data-mark"))).toEqual(["failed", "running", "passed"]);
    const link = await screen.findByRole("link", { name: /e2e failed at playwright › Run tests/ });
    expect(link.getAttribute("href")).toBe("https://github.com/job/30");
    expect(link.getAttribute("rel")).toBe("noreferrer");
    const running = await screen.findByTestId("status-pull-3");
    expect(running.textContent).toContain("ci: test, step 4 of 9 cargo test");
    expect(running.querySelector(".status-read")?.textContent).toMatch(/^\d+s ago$/);
    // The green one says so and asked for nothing.
    expect(screen.getByTestId("status-pull-1").querySelector(".status-run")?.textContent).toBe("");
    expect(screen.getByTestId("status-pull-1").textContent).toContain("passed");
    expect(asked.sort()).toEqual([2, 3]);
    // No steps line: the runs were readable.
    expect(screen.queryByTestId("status-no-steps")).toBeNull();
    // Issues with no pull request sit behind one line, with their state.
    const rest = screen.getByTestId("status-without-pull");
    expect(within(rest).getByText("1 issue with no pull request")).toBeTruthy();
    expect(within(rest).getByText("Planned")).toBeTruthy();
    fireEvent.click(within(rows[0] as HTMLElement).getByRole("button", { name: new RegExp(`${REPO}#10$`) }));
    expect(onOpenIssue).toHaveBeenCalledWith({ repo: REPO, number: 10 });
    fireEvent.click(within(rows[0] as HTMLElement).getByRole("button", { name: "PR #2" }));
    expect(onOpenPull).toHaveBeenCalledWith(REPO, 2);
  });

  it("says once that steps are not readable when the answer is check runs", async () => {
    const p2 = pull(2, { checks: "red" });
    const p3 = pull(3, { checks: "pending" });
    serve({ 2: runsOf(p2, [run("playwright", "completed", "failure")], { source: "checks" }), 3: runsOf(p3, [run("build", "in_progress", null)], { source: "checks" }) });
    render(<StatusView overview={ov()} onOpenIssue={() => {}} onOpenPull={() => {}} />);
    await waitFor(() => expect(screen.getByTestId("status-pull-2").textContent).toContain("playwright failed"));
    expect(screen.getAllByTestId("status-no-steps")).toHaveLength(1);
    expect(screen.getByTestId("status-no-steps").textContent).toBe("Steps are not readable: the GitHub App lacks Actions: read.");
  });

  it("keeps the folded checks and says so when the runs cannot be read", async () => {
    serve({ 2: 502, 3: 429 });
    render(<StatusView overview={ov()} onOpenIssue={() => {}} onOpenPull={() => {}} />);
    await waitFor(() => expect(screen.getByTestId("status-pull-2").textContent).toContain("could not read runs"));
    expect(screen.getByTestId("status-pull-2").textContent).toContain("failed");
  });

  it("asks again every 20 s while a run is unfinished, and not while the page is hidden", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const p3 = pull(3, { checks: "pending" });
    const asked = serve({ 3: runsOf(p3, [run("ci", "in_progress", null)]) });
    render(<StatusView overview={overview({ pulls: [{ repo: REPO, truncated: false, pulls: [p3] }] })} onOpenIssue={() => {}} onOpenPull={() => {}} />);
    await waitFor(() => expect(asked).toHaveLength(1));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(ASK_UNFINISHED_MS - 6_000);
    });
    expect(asked).toHaveLength(1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(12_000);
    });
    expect(asked).toHaveLength(2);
    const hidden = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(ASK_UNFINISHED_MS * 3);
    });
    expect(asked).toHaveLength(2);
    hidden.mockReturnValue("visible");
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
      await vi.advanceTimersByTimeAsync(100);
    });
    expect(asked).toHaveLength(3);
  });

  it("asks for at most four at a time", async () => {
    const pulls = [1, 2, 3, 4, 5, 6, 7].map((n) => pull(n, { checks: "red" }));
    let open = 0;
    let most = 0;
    const release: (() => void)[] = [];
    vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
      const n = Number(/\/(\d+)\/runs/.exec(String(input))?.[1]);
      open += 1;
      most = Math.max(most, open);
      await new Promise<void>((r) => release.push(r));
      open -= 1;
      return json(runsOf(pull(n, { checks: "red" }), [run("ci", "completed", "failure")]));
    });
    render(<StatusView overview={overview({ pulls: [{ repo: REPO, truncated: false, pulls }] })} onOpenIssue={() => {}} onOpenPull={() => {}} />);
    await waitFor(() => expect(release).toHaveLength(AT_ONCE));
    while (release.length > 0) {
      await act(async () => {
        release.shift()?.();
        await Promise.resolve();
      });
      await new Promise((r) => setTimeout(r, 5));
    }
    await waitFor(() => expect(screen.getByTestId("status-pull-7").textContent).toContain("ci failed"));
    expect(most).toBe(AT_ONCE);
  });

  it("says there are no open pull requests when there are none", () => {
    serve({});
    render(<StatusView overview={overview({ issues: [issue(11, "web")] })} onOpenIssue={() => {}} onOpenPull={() => {}} />);
    expect(screen.getByText("No open pull requests.")).toBeTruthy();
    expect(screen.getByText("1 issue with no pull request")).toBeTruthy();
  });
});
