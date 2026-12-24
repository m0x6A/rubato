import { configure, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { issue, realMap } from "../../../test/fixtures.ts";
import type { ApprovalState, DraftApproveRequest, DraftSummary, IssueSummary, LaunchLog, Me, SessionLogEntry, SessionState } from "../../protocol.ts";
import { draftLaunches, newestOfKind, summaryText } from "./ApproveDraft.tsx";
import { ReviewPage, reviewLaunches, reviewsOf } from "./ReviewPage.tsx";
import { TopicsContext } from "../topics/index.ts";
import { DraftSection, WhereItFits } from "./index.ts";

afterEach(() => {
  vi.restoreAllMocks();
  localStorage.clear();
});
configure({ asyncUtilTimeout: 5000 });

const DRAFT = "d0000000-0000-4000-8000-000000000001";
const LAUNCH = "1a000000-0000-4000-8000-000000000001";
const OLD_LAUNCH = "1a000000-0000-4000-8000-000000000002";
const BRANCH = "issue/122-plan-in-rubato";
const SHA = "22e89bdc981e97d34dc7057747332a8e23cdf0e9";
const earlier = new Date(Date.now() - 3_600_000).toISOString();
const now = new Date().toISOString();
const alice: Me = { login: "alice" };
const bob: Me = { login: "bob" };

const session = (extra: Partial<SessionState> = {}): SessionState => ({
  companion_id: "c1",
  user: "alice",
  cwd: "/w/122",
  branch: BRANCH,
  launch_id: LAUNCH,
  source: "hook",
  status: "idle",
  last_seen: now,
  ...extra,
});

const draft = (extra: Partial<DraftSummary> = {}): DraftSummary => ({ draft_id: DRAFT, branch: BRANCH, owner: "alice", rev: 3, at: now, plan_sha: SHA, bundle_hash: "b3", live: true, ...extra });

const drafted = (d: Partial<DraftSummary> = {}, extra: Partial<IssueSummary> = {}): IssueSummary =>
  issue(122, "web", { draft: draft(d), sessions: [session(), session({ launch_id: OLD_LAUNCH, session_id: "s0" })], ...extra });

const entry = (kind: SessionLogEntry["kind"], text: string, at = now): SessionLogEntry => ({ session_id: "s1", prompt_id: `p-${kind}-${at}`, role: kind === "prompt" ? "user" : "assistant", kind, text, at });

const json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status });

const LOGS: Record<string, SessionLogEntry[]> = {
  [LAUNCH]: [entry("prompt", "write the plan"), entry("review", "Review: full — passed\n\nAll rows checked."), entry("summary", "Summary: we chose the tmux paste\nand hook payloads.")],
  [OLD_LAUNCH]: [entry("summary", "Summary: an older summary", earlier)],
};

/** A server with the draft, its revisions, the two launch logs and the approve route. */
function serve(approve: (req: DraftApproveRequest) => Response = (req) => json({ approval_id: "ap1", approved_by: "bob", approved_at: now, self_approved: false, plan_sha: req.plan_sha, bundle_hash: "b3", created: true })) {
  const posted: DraftApproveRequest[] = [];
  const fetch = vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
    const url = String(input);
    const log = /^\/api\/launches\/([^/]+)\/log$/.exec(url);
    if (log) {
      const id = decodeURIComponent(log[1] as string);
      return json({ launch_id: id, entries: LOGS[id] ?? [] } satisfies LaunchLog);
    }
    if (url === "/api/plans/drafts/approve" && init?.method === "POST") {
      const req = JSON.parse(String(init.body)) as DraftApproveRequest;
      posted.push(req);
      return approve(req);
    }
    if (url === `/api/drafts/${DRAFT}`) {
      return json({ draft_id: DRAFT, issue: { repo: "m0x6A/rubato", number: 122 }, branch: BRANCH, owner: "alice", revisions: [1, 2, 3].map((rev) => ({ rev, at: now, plan_sha: rev === 3 ? SHA : `p${rev}`, bundle_hash: `b${rev}` })) });
    }
    if (url.startsWith(`/api/drafts/${DRAFT}/revisions/`)) {
      return json({ draft_id: DRAFT, rev: 3, at: now, plan_sha: SHA, bundle_hash: "b3", files: [{ path: "docs/plans/122.md", text: "# Plan\n" }] });
    }
    return json({ error: "unknown api path" }, 404);
  });
  return { posted, urls: () => fetch.mock.calls.map((c) => String(c[0])) };
}

const form = () => screen.findByTestId("approve-draft");
const summaryBox = () => screen.getByRole("textbox", { name: "Summary of the discussion" });

describe("approve a draft in Rubato (ADR 0054)", () => {
  it("is not offered until the cutover is set: the server would refuse it", async () => {
    serve();
    render(<DraftSection issue={drafted()} me={bob} />);
    await screen.findAllByRole("button", { name: /^Revision \d+/ });
    expect(screen.queryByTestId("approve-draft")).not.toBeInTheDocument();
  });

  it("starts the summary from the agent's newest Summary: reply of the owner's launches on the branch, and shows its review", async () => {
    const { urls } = serve();
    render(<DraftSection issue={drafted()} me={bob} approvalsInRubato />);
    const f = await form();
    expect(within(f).getByRole("heading", { name: "Approve revision 3" })).toBeInTheDocument();
    await waitFor(() => expect(summaryBox()).toHaveValue("we chose the tmux paste\nand hook payloads."));
    expect(f).toHaveTextContent("The agent's review");
    expect(f).toHaveTextContent("Review: full — passed");
    // The review reads on a page of its own (issue #380): here, one line and the way there.
    expect(within(f).getByRole("link", { name: "Read the review" })).toHaveAttribute("href", "#/issues/m0x6A/rubato/122/review");
    expect(f).not.toHaveTextContent("All rows checked.");
    expect(urls()).toContain(`/api/launches/${LAUNCH}/log`);
    expect(urls()).toContain(`/api/launches/${OLD_LAUNCH}/log`);
  });

  it("posts the newest revision's sha, its number and the summary as edited, and says it was approved", async () => {
    const { posted } = serve();
    render(<DraftSection issue={drafted()} me={bob} approvalsInRubato />);
    await form();
    await waitFor(() => expect(summaryBox()).not.toBeDisabled());
    fireEvent.change(summaryBox(), { target: { value: "We chose b." } });
    fireEvent.click(screen.getByRole("button", { name: "Approve" }));
    await screen.findByText("Approved revision 3 as you.");
    expect(posted).toEqual([{ repo: "m0x6A/rubato", number: 122, branch: BRANCH, plan_sha: SHA, rev: 3, summary: "We chose b." }]);
    expect(screen.queryByRole("button", { name: "Approve" })).not.toBeInTheDocument();
  });

  it("says when the owner approves their own agent's plan: allowed, and recorded as self", async () => {
    serve((req) => json({ approval_id: "ap1", approved_by: "alice", approved_at: now, self_approved: true, plan_sha: req.plan_sha, bundle_hash: "b3", created: true }));
    render(<DraftSection issue={drafted()} me={alice} approvalsInRubato />);
    const f = await form();
    expect(f).toHaveTextContent("recorded as self-approval");
    await waitFor(() => expect(summaryBox()).not.toBeDisabled());
    fireEvent.click(screen.getByRole("button", { name: "Approve" }));
    await screen.findByText("Approved revision 3 as you (self).");
  });

  it("puts a refusal in words with its code", async () => {
    serve(() => json({ reason: "not_settled" }, 409));
    render(<DraftSection issue={drafted()} me={bob} approvalsInRubato />);
    await form();
    await waitFor(() => expect(summaryBox()).not.toBeDisabled());
    fireEvent.click(screen.getByRole("button", { name: "Approve" }));
    await screen.findByText("The session is still working on the draft; approve when it waits for input (not_settled)");
    expect(screen.getByRole("button", { name: "Approve" })).toBeEnabled();
  });

  it("cannot be pressed while the plan links files that are not written yet", async () => {
    const { posted } = serve();
    render(<DraftSection issue={drafted({ missing: ["docs/plans/122-x/design.md"] })} me={bob} approvalsInRubato />);
    await form();
    await waitFor(() => expect(summaryBox()).not.toBeDisabled());
    expect(screen.getByRole("button", { name: "Approve" })).toBeDisabled();
    expect(screen.getByTestId("approve-why")).toHaveTextContent("The plan links files that are not written yet.");
    expect(posted).toEqual([]);
  });

  it("changes asked for and not settled are said at the approval, and going past them is on the button (ADR 0093)", async () => {
    const { posted } = serve();
    const changes = { id: "c1", kind: "changes" as const, text: "Say who is woken", issue: { repo: "m0x6A/rubato", number: 122 }, draft: { branch: BRANCH, rev: 3, section: "O-rows" }, asked_by: "carol", waits_for: ["alice"], at: now, state: "open" as const };
    const at = (topics: (typeof changes)[]) => (
      <TopicsContext.Provider value={{ view: { topics, members: ["alice", "bob", "carol"] }, me: bob, raise: vi.fn(), act: vi.fn() }}>
        <DraftSection issue={drafted()} me={bob} approvalsInRubato />
      </TopicsContext.Provider>
    );
    const { rerender } = render(at([]));
    const f = await form();
    await waitFor(() => expect(summaryBox()).not.toBeDisabled());
    expect(within(f).getByRole("button", { name: "Approve" })).toHaveClass("primary");
    rerender(at([changes]));
    expect(screen.getByTestId("changes-open")).toHaveTextContent("carol asked for changes, and they are not settled.");
    expect(within(f).getByRole("button", { name: "Approve anyway" })).not.toHaveClass("primary");
    fireEvent.click(within(f).getByRole("button", { name: "Approve anyway" }));
    await waitFor(() => expect(posted).toHaveLength(1));
    expect(posted[0]).toMatchObject({ rev: 3, over_changes: ["c1"] });
  });

  it("someone who asked meanwhile stops the approval, in words", async () => {
    serve(() => json({ reason: "changes_asked", asked_by: ["carol"] }, 409));
    render(<DraftSection issue={drafted()} me={bob} approvalsInRubato />);
    await form();
    await waitFor(() => expect(summaryBox()).not.toBeDisabled());
    fireEvent.click(screen.getByRole("button", { name: "Approve" }));
    await screen.findByText("Someone just asked for changes; read them, then approve (changes_asked)");
  });

  it("shows the approval instead of the form once this revision is approved in Rubato", async () => {
    serve();
    const approval: ApprovalState = { record: { author: "alice", created_at: now, issue: { repo: "m0x6A/rubato", number: 122 }, sha: SHA, source: "rubato", approval_id: "ap1", url: "" }, version: "current", current_sha: SHA };
    render(<DraftSection issue={drafted({}, { approval })} me={bob} approvalsInRubato />);
    const shown = await screen.findByTestId("draft-approved");
    expect(shown).toHaveTextContent("approved revision 3 by alice (self)");
    expect(screen.queryByTestId("approve-draft")).not.toBeInTheDocument();
  });
});

describe("Accept plan after the cutover", () => {
  const planned = issue(122, "web", { plan_sha: SHA, fit: { fits: true, reasons: [] } as NonNullable<IssueSummary["fit"]> });

  it("is offered before the cutover", () => {
    render(<WhereItFits issue={planned} map={realMap()} me={bob} onNotice={() => {}} />);
    expect(screen.getByRole("button", { name: "Accept plan" })).toBeInTheDocument();
  });

  it("gives way to approving the draft once the cutover is set", () => {
    render(<WhereItFits issue={planned} map={realMap()} me={bob} onNotice={() => {}} approvalsInRubato />);
    expect(screen.queryByRole("button", { name: "Accept plan" })).not.toBeInTheDocument();
    expect(screen.getByTestId("approve-in-rubato")).toHaveTextContent("Plans are approved in Rubato on this server");
  });
});

describe("where the summary comes from", () => {
  it("strips the Summary: label and keeps the rest", () => {
    expect(summaryText(entry("summary", "  Summary: one\ntwo "))).toBe("one\ntwo");
  });

  it("takes the newest entry of a kind", () => {
    const a = entry("summary", "Summary: a", earlier);
    const b = entry("summary", "Summary: b", now);
    expect(newestOfKind([b, a, entry("reply", "x")], "summary")).toBe(b);
    expect(newestOfKind([a], "review")).toBeNull();
  });

  it("reads only the owner's launched sessions on the draft's branch", () => {
    const i = drafted({}, { sessions: [session(), session({ user: "bob", launch_id: "other" }), session({ branch: "issue/122-else", launch_id: "elsewhere" }), session({ launch_id: null }), session()] });
    expect(draftLaunches(i, draft())).toEqual([LAUNCH]);
  });
});

describe("the agent's design review as a page (issue #380)", () => {
  const REF = { repo: "m0x6A/rubato", number: 122 };
  const MD = "Review: full — passed\n\n## Risk map\n\n| Rank | Where |\n| --- | --- |\n| 1 | the seam |\n\n- **one** bullet\n\n<b>not html</b>";

  it("renders the newest review as Markdown, raw one click away, earlier ones folded", async () => {
    LOGS[LAUNCH] = [entry("review", MD), entry("summary", "Summary: s")];
    LOGS[OLD_LAUNCH] = [entry("review", "Review: small — left open", earlier)];
    serve();
    const onBack = vi.fn();
    render(<ReviewPage issueRef={REF} issue={drafted()} onBack={onBack} />);
    const page = screen.getByTestId("review-page");
    expect(await within(page).findByRole("heading", { name: "Risk map" })).toBeInTheDocument();
    const body = within(page).getAllByTestId("md-body")[0] as HTMLElement;
    expect(within(body).getByRole("table")).toBeInTheDocument();
    expect(within(body).getByText("one").tagName).toBe("STRONG");
    // Untrusted text: raw HTML shows as text, never as an element (ADR 0079).
    expect(body.querySelector("b")).toBeNull();
    expect(screen.getByTestId("review-by")).toHaveTextContent("By alice's agent");
    expect(within(page).getByTestId("review-earlier")).toHaveTextContent("1 earlier review");
    fireEvent.click(within(page).getAllByTestId("plan-text-raw")[0] as HTMLElement);
    expect(page.querySelector("pre.draft-text")?.textContent).toBe(MD);
    fireEvent.click(within(page).getByRole("button", { name: "← the plan" }));
    expect(onBack).toHaveBeenCalled();
  });

  it("says so when there is no review, and when the issue is not tracked", async () => {
    LOGS[LAUNCH] = [entry("reply", "hello")];
    LOGS[OLD_LAUNCH] = [];
    serve();
    const { unmount } = render(<ReviewPage issueRef={REF} issue={drafted()} onBack={() => {}} />);
    expect(await screen.findByTestId("review-none")).toHaveTextContent("The agent has not replied with a Review: yet.");
    unmount();
    render(<ReviewPage issueRef={REF} issue={null} onBack={() => {}} />);
    expect(screen.getByTestId("review-page")).toHaveTextContent("is not among the issues Rubato tracks");
  });

  it("reads each launched session once and orders reviews newest first", () => {
    expect(reviewLaunches(drafted())).toEqual([{ launch: LAUNCH, owner: "alice" }, { launch: OLD_LAUNCH, owner: "alice" }]);
    const old = entry("review", "Review: a", earlier);
    const fresh = entry("review", "Review: b");
    const got = reviewsOf([{ owner: "alice", entries: [old, entry("reply", "x")] }, { owner: "bob", entries: [fresh] }]);
    console.log(`checked ${got.length} reviews`);
    expect(got.map((r) => [r.owner, r.entry.text])).toEqual([["bob", "Review: b"], ["alice", "Review: a"]]);
  });
});
