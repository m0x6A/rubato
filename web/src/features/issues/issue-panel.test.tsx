import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { companion, issue, overview } from "../../../test/fixtures.ts";
import { IssuePanel } from "../../../test/IssuePanel.tsx";
import { ownConnectedCompanions } from "./own.ts";

const me = { login: "m0x6A" };

function renderPanel(ov: ReturnType<typeof overview>, selected = ov.issues[0] ?? null, onLaunch = vi.fn()) {
  render(<IssuePanel overview={ov} me={me} selected={selected} selection={null} onSelect={() => {}} onClearSelection={() => {}} onLaunch={onLaunch} onPin={() => {}} onUnpin={() => {}} />);
  return onLaunch;
}

describe("start session button (ADR 0004: own tmux only)", () => {
  it("is absent when the only connected companion belongs to another user", () => {
    const ov = overview({ issues: [issue(1, "rubato-protocol")], companions: [companion("alice", true)] });
    renderPanel(ov);
    expect(screen.queryByTestId("start-session")).toBeNull();
    expect(screen.getByTestId("no-companion")).toBeInTheDocument();
    expect(ownConnectedCompanions(ov, me)).toEqual([]);
  });

  it("is absent when my companion is paired but not connected, or revoked", () => {
    renderPanel(overview({ issues: [issue(1, "rubato-protocol")], companions: [companion("m0x6A", false), companion("m0x6A", true, { revoked_at: new Date().toISOString() })] }));
    expect(screen.queryByTestId("start-session")).toBeNull();
  });

  it("is present for my own connected companion and launches the selected issue", () => {
    const ov = overview({ issues: [issue(4, "rubato-companion")], companions: [companion("alice", true), companion("m0x6A", true)] });
    const onLaunch = renderPanel(ov);
    const button = screen.getByTestId("start-session");
    expect(button).toBeEnabled();
    fireEvent.click(button);
    expect(onLaunch).toHaveBeenCalledWith({ repo: "m0x6A/rubato", number: 4 });
  });

  it("an issue that is not pinned offers Pin to… as its one next step, not a disabled Start (issue #357)", () => {
    const ov = overview({ issues: [issue(5, "web", { pins: [] })], companions: [companion("m0x6A", true)] });
    renderPanel(ov);
    expect(screen.queryByTestId("start-session")).toBeNull();
    expect(screen.getByTestId("issue-next")).toHaveAttribute("data-next", "pin");
    expect(within(screen.getByTestId("next-step")).getByRole("button", { name: "Pin m0x6A/rubato#5 to…" })).toBeInTheDocument();
    expect(screen.getByTestId("issue-next")).toHaveTextContent("not on the map yet");
  });

  it("the header offers exactly one primary step, whatever the issue's state", () => {
    const states = [
      issue(1, "web"),
      issue(2, "web", { pins: [] }),
      issue(3, "web", { sessions: [{ companion_id: "c1", user: "m0x6A", cwd: "/w", source: "hook", status: "working", last_seen: new Date().toISOString() }] }),
      issue(4, "web", { finished: true, closed: true }),
    ];
    let checked = 0;
    for (const i of states) {
      const { unmount } = render(<IssuePanel overview={overview({ issues: [i], companions: [companion("m0x6A", true)] })} me={me} selected={i} selection={null} onSelect={() => {}} onClearSelection={() => {}} onLaunch={() => {}} onPin={() => {}} onUnpin={() => {}} />);
      const head = screen.getByTestId("issue-detail").querySelector(".issue-head") as HTMLElement;
      const primaries = head.querySelectorAll('.primary, [data-testid="next-step"]');
      expect(primaries.length, `issue ${i.issue.number}`).toBeLessThanOrEqual(1);
      expect(primaries.length, `issue ${i.issue.number}`).toBe(i.finished ? 0 : 1);
      checked += 1;
      unmount();
    }
    console.log(`checked ${checked} issue headers for one primary step`);
  });
});

describe("a finished issue's plan is read, not acted on (#265, issue #357)", () => {
  it("offers no Accept, Import, Approve or Resume; an open one's parked draft can be resumed", async () => {
    const now = new Date().toISOString();
    const ref = (n: number) => ({ repo: "m0x6A/rubato", number: n });
    const draft = (n: number) => ({ draft_id: `00000000-0000-0000-0000-00000000000${n}`, rev: 2, at: now, branch: `issue/${n}-x`, bundle_hash: "b", plan_sha: "p", owner: "m0x6A", live: false, fits: true });
    const plan = (n: number) => ({ issue: ref(n), path: `docs/plans/${n}.md`, git_ref: `issue/${n}-x`, affected_parts: [{ node: "web", status: "affected", change: "x", seams: [] }], o_rows: [] });
    const fetch = vi.spyOn(globalThis, "fetch").mockImplementation(async () => new Response(JSON.stringify({ draft_id: draft(4).draft_id, branch: "issue/4-x", issue: ref(4), owner: "m0x6A", revisions: [] }), { status: 200 }));
    const done = issue(4, "web", { plan: plan(4) as never, fit: { fits: true } as never, closed: true, finished: true, draft: draft(4), outside_rubato: true });
    const open = issue(6, "web", { plan: plan(6) as never, fit: { fits: true } as never, draft: draft(6) });
    const ov = overview({ issues: [done, open], companions: [companion("m0x6A", true)], comment_approvals_until: now });
    const { unmount } = render(<IssuePanel overview={ov} me={me} selected={done} selection={null} onSelect={() => {}} onClearSelection={() => {}} onLaunch={() => {}} onPin={() => {}} onUnpin={() => {}} />);
    expect(screen.getByTestId("finished-note")).toBeInTheDocument();
    expect(await screen.findByTestId("draft")).toBeInTheDocument();
    for (const id of ["accept-plan", "import-plan", "approve-draft", "resume-draft", "issue-next"]) {
      expect(screen.queryByTestId(id), id).toBeNull();
    }
    unmount();
    // Must fail on purpose if these are gone for every plan: the open one's draft can be resumed.
    render(<IssuePanel overview={ov} me={me} selected={open} selection={null} onSelect={() => {}} onClearSelection={() => {}} onLaunch={() => {}} onPin={() => {}} onUnpin={() => {}} />);
    expect(await screen.findByTestId("resume-draft")).toBeInTheDocument();
    expect(screen.getByTestId("issue-next")).toHaveAttribute("data-next", "resume");
    fetch.mockRestore();
  });
});

describe("a pin on a retired part (ADR 0077)", () => {
  it("stays in the issue detail, marked retired", () => {
    const pinned = issue(612, "tmux-ide");
    const ov = overview({ issues: [pinned] });
    render(<IssuePanel overview={ov} me={null} selected={pinned} selection={null} onSelect={() => {}} onClearSelection={() => {}} onLaunch={() => {}} onPin={() => {}} onUnpin={() => {}} />);
    expect(screen.getByText("tmux-ide").closest("li")).toHaveTextContent("node tmux-ide (retired)");
  });
});

describe("issue list", () => {
  it("shows progress badges and sorts blocked first", () => {
    const now = new Date().toISOString();
    const ov = overview({
      issues: [
        issue(1, "web", { progress: { issue: { repo: "m0x6A/rubato", number: 1 }, state: "done", last_seen: now } }),
        issue(2, "web", { progress: { issue: { repo: "m0x6A/rubato", number: 2 }, state: "blocked", last_seen: now, reason: "cap hit" } }),
        issue(3, "web", { progress: { issue: { repo: "m0x6A/rubato", number: 3 }, state: "building", last_seen: now } }),
      ],
    });
    renderPanel(ov, null);
    const rows = screen.getAllByTestId(/^issue-\d+$/).map((el) => el.getAttribute("data-testid"));
    // The done one is not in the default list (#265).
    expect(rows).toEqual(["issue-2", "issue-3"]);
    expect(screen.getByText("Blocked")).toBeInTheDocument();
  });
});

describe("open on GitHub by default, finished on request (#265)", () => {
  const now = new Date().toISOString();
  const at = (n: number, state: "designed" | "done" | "building") => ({ issue: { repo: "m0x6A/rubato", number: n }, state, last_seen: now });
  const mixed = () =>
    overview({
      issues: [
        issue(1, "web", { progress: at(1, "designed") }),
        issue(2, "web", { progress: at(2, "done") }),
        issue(3, "web", { progress: at(3, "designed"), closed: true, finished: true }),
        // Closed on GitHub with an agent still working: the server says not finished.
        issue(4, "web", { progress: at(4, "building"), closed: true }),
      ],
      companions: [companion("m0x6A", true)],
    });
  const rows = () => screen.getAllByTestId(/^issue-\d+$/).map((el) => el.getAttribute("data-testid"));

  it("lists only what is not finished, and says how many are", () => {
    renderPanel(mixed(), null);
    expect(rows()).toEqual(["issue-4", "issue-1"]);
    expect(screen.getByTestId("issues-view-open")).toHaveTextContent("Open (2)");
    expect(screen.getByTestId("issues-view-done")).toHaveTextContent("Done (2)");
    expect(screen.getByTestId("issues-view-open")).toHaveAttribute("aria-pressed", "true");
  });

  it("Done lists the finished ones, the closed one marked, with nothing to pin or drag", () => {
    renderPanel(mixed(), null);
    fireEvent.click(screen.getByTestId("issues-view-done"));
    expect(rows().sort()).toEqual(["issue-2", "issue-3"]);
    expect(screen.getByTestId("issue-3")).toHaveTextContent("closed");
    expect(screen.getByTestId("issue-2")).not.toHaveTextContent("closed");
    expect(screen.getByTestId("issue-3")).not.toHaveAttribute("draggable", "true");
    expect(screen.queryByText("Pin to…")).toBeNull();
    expect(screen.queryByTestId("backlog")).toBeNull();
  });

  it("says so when nothing is open and when nothing is finished", () => {
    const ov = overview({ issues: [issue(2, "web", { progress: at(2, "done") })] });
    renderPanel(ov, null);
    expect(screen.getByTestId("no-tracked-issues")).toHaveTextContent("Nothing open on GitHub is tracked here. 1 finished: see Done.");
    fireEvent.click(screen.getByTestId("issues-view-done"));
    expect(rows()).toEqual(["issue-2"]);
  });

  it("a finished issue's detail starts nothing; an open one's still does", () => {
    const ov = mixed();
    const { unmount } = render(<IssuePanel overview={ov} me={me} selected={ov.issues[2]!} selection={null} onSelect={() => {}} onClearSelection={() => {}} onLaunch={() => {}} onPin={() => {}} onUnpin={() => {}} />);
    expect(screen.getByTestId("finished-note")).toHaveTextContent("Closed on GitHub.");
    expect(screen.getByTestId("closed-badge")).toBeInTheDocument();
    expect(screen.queryByTestId("start-session")).toBeNull();
    expect(screen.queryByTestId("no-companion")).toBeNull();
    unmount();
    // Must fail on purpose if the gate is the closed flag and not the server's decision.
    renderPanel(ov, ov.issues[3]!);
    expect(screen.getByTestId("start-session")).toBeInTheDocument();
    expect(screen.getByTestId("closed-badge")).toBeInTheDocument();
    expect(screen.queryByTestId("finished-note")).toBeNull();
  });
});

describe("spend over time in the instruments (issue #103)", () => {
  it("draws the sparkline after the gauge for an issue with history, and none without", () => {
    const history = [
      { at: "2026-11-13T08:00:00Z", usd: 1 },
      { at: "2026-11-13T08:15:00Z", usd: 4 },
    ];
    const withCap = issue(1, "web", { spend_usd: 4, spend_history: history, plan: { issue: { repo: "m0x6A/rubato", number: 1 }, path: "docs/plans/1.md", affected_parts: [], spend_cap_usd: 25 } });
    const { container, unmount } = render(<IssuePanel overview={overview({ issues: [withCap] })} me={me} selected={withCap} selection={null} onSelect={() => {}} onClearSelection={() => {}} onLaunch={() => {}} onPin={() => {}} onUnpin={() => {}} />);
    const kids = [...container.querySelector(".instruments")!.children].map((el) => el.className);
    expect(kids.indexOf("sparkline")).toBeGreaterThan(kids.indexOf("gauge"));
    expect(kids.indexOf("gauge")).toBeGreaterThanOrEqual(0);
    unmount();
    const without = issue(2, "web");
    renderPanel(overview({ issues: [without] }), without);
    expect(document.querySelector(".instruments .sparkline")).toBeNull();
  });
});

describe("pins on the issue detail and the part filter (N18)", () => {
  it("unpin posts a delete", () => {
    const onUnpin = vi.fn();
    const ov = overview({ issues: [issue(7, "web", { pins: [{ kind: "node", id: "web" }, { kind: "seam", id: "web-server" }] })] });
    render(<IssuePanel overview={ov} me={me} selected={ov.issues[0] ?? null} selection={null} onSelect={() => {}} onClearSelection={() => {}} onLaunch={() => {}} onPin={() => {}} onUnpin={onUnpin} />);
    const buttons = screen.getAllByRole("button", { name: "unpin" });
    expect(buttons).toHaveLength(2);
    fireEvent.click(buttons[1] as HTMLElement);
    expect(onUnpin).toHaveBeenCalledTimes(1);
    expect(onUnpin).toHaveBeenCalledWith({ issue: { repo: "m0x6A/rubato", number: 7 }, target: { kind: "seam", id: "web-server" } });
  });

  it("a part filter lists its issues", () => {
    const onClear = vi.fn();
    const ov = overview({ issues: [issue(1, "web"), issue(2, "rubato-server"), issue(3, "web")] });
    render(<IssuePanel overview={ov} me={me} selected={null} selection={{ kind: "node", id: "web" }} onSelect={() => {}} onClearSelection={onClear} onLaunch={() => {}} onPin={() => {}} onUnpin={() => {}} />);
    expect(screen.getAllByTestId(/^issue-\d+$/).map((el) => el.getAttribute("data-testid"))).toEqual(["issue-1", "issue-3"]);
    fireEvent.click(screen.getByRole("button", { name: "show all" }));
    expect(onClear).toHaveBeenCalledTimes(1);
  });
});

describe("seam selection (S4)", () => {
  // A part and a seam may share an id; the filter must not confuse them.
  const ov = () =>
    overview({
      issues: [issue(1, "web"), issue(2, "web", { pins: [{ kind: "seam", id: "web" }] }), issue(3, "web", { pins: [{ kind: "seam", id: "web-server" }] }), issue(4, "web", { pins: [{ kind: "node", id: "web" }, { kind: "seam", id: "web-server" }] })],
    });
  const listed = () => screen.queryAllByTestId(/^issue-\d+$/).map((el) => el.getAttribute("data-testid"));
  const panel = (selection: { kind: "node" | "seam"; id: string }) =>
    render(<IssuePanel overview={ov()} me={me} selected={null} selection={selection} onSelect={() => {}} onClearSelection={() => {}} onLaunch={() => {}} onPin={() => {}} onUnpin={() => {}} />);

  it("a seam filter matches only seam pins", () => {
    const { unmount } = panel({ kind: "seam", id: "web-server" });
    expect(listed()).toEqual(["issue-3", "issue-4"]);
    expect(screen.getByTestId("map-filter")).toHaveTextContent("pinned to seam web-server");
    unmount();

    panel({ kind: "seam", id: "web" });
    expect(listed()).toEqual(["issue-2"]);
  });

  it("a part filter no longer matches a seam pin with the same id", () => {
    panel({ kind: "node", id: "web" });
    expect(listed()).toEqual(["issue-1", "issue-4"]);
  });

  it("says which part or seam has no issue instead of an empty list", () => {
    panel({ kind: "seam", id: "companion-server" });
    expect(listed()).toEqual([]);
    expect(screen.getByTestId("no-tracked-issues")).toHaveTextContent("No open issue is pinned to seam companion-server.");
  });
});

describe("pinning from the list (S3)", () => {
  it("a tracked row is draggable and its Pin to… menu adds a pin", async () => {
    const { dataTransfer } = await import("../../../test/dnd.ts");
    const { getIssueDrag } = await import("../../shared/dnd.ts");
    const onPin = vi.fn();
    const onSelect = vi.fn();
    const ov = overview({ issues: [issue(7, "web")] });
    render(<IssuePanel overview={ov} me={me} selected={null} selection={null} onSelect={onSelect} onClearSelection={() => {}} onLaunch={() => {}} onPin={onPin} onUnpin={() => {}} />);
    const row = screen.getByTestId("issue-7");
    const dt = dataTransfer();
    fireEvent.dragStart(row, { dataTransfer: dt });
    expect(getIssueDrag({ dataTransfer: dt })).toEqual({ repo: "m0x6A/rubato", number: 7 });

    fireEvent.click(screen.getByRole("button", { name: "Pin m0x6A/rubato#7 to…" }));
    // Where it is pinned already is shown and cannot be chosen again.
    const here = screen.getByRole("menuitem", { name: /^web\b.*pinned here/ });
    expect(here).toHaveAttribute("aria-disabled", "true");
    fireEvent.click(here);
    expect(onPin).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("menuitem", { name: /^rubato-server\b/ }));
    expect(onPin).toHaveBeenCalledWith({ repo: "m0x6A/rubato", number: 7 }, { kind: "node", id: "rubato-server" });
    // Using the menu does not open the issue.
    expect(onSelect).not.toHaveBeenCalled();
  });
});

describe("opening an issue", () => {
  it("moves focus to the issue's heading", () => {
    const ov = overview({ issues: [issue(7, "web")] });
    const props = { overview: ov, me, selection: null, onSelect: () => {}, onClearSelection: () => {}, onLaunch: () => {}, onPin: () => {}, onUnpin: () => {} };
    const { rerender } = render(<IssuePanel {...props} selected={null} />);
    expect(document.body).toHaveFocus();
    rerender(<IssuePanel {...props} selected={ov.issues[0] ?? null} />);
    const heading = screen.getByRole("heading", { name: "m0x6A/rubato#7" });
    expect(heading).toHaveAttribute("tabindex", "-1");
    expect(heading).toHaveFocus();
  });
});

describe("messages for launched sessions (plan 122, ADR 0051)", () => {
  it("a session Rubato launched gets a Conversation section; one it did not launch does not", () => {
    const fetch = vi.spyOn(globalThis, "fetch");
    const now = new Date().toISOString();
    const base = { companion_id: "c1", user: "alice", cwd: "/w/9", source: "hook" as const, status: "idle" as const, last_seen: now };
    const launched = issue(9, "web", { sessions: [{ ...base, session_id: "s1", launch_id: "6f1c0c1e-0000-4000-8000-000000000009", spend_usd: 1.25 }, { ...base, session_id: "s2" }] });
    renderPanel(overview({ issues: [launched] }), launched);
    // The sessions are a part of the issue of their own (issue #357).
    expect(screen.getByTestId("section-sessions")).toHaveTextContent("Sessions2");
    fireEvent.click(screen.getByTestId("section-sessions"));
    const toggles = screen.getAllByRole("button", { name: /Conversation/ });
    expect(toggles).toHaveLength(1);
    // The session row itself is unchanged: its spend still reads in dollars.
    expect(screen.getByText("$1.25")).toBeInTheDocument();
    // Someone else's session starts collapsed, so opening the issue reads nothing yet.
    expect(toggles[0]).toHaveAttribute("aria-expanded", "false");
    expect(fetch).not.toHaveBeenCalled();
    fetch.mockRestore();
  });
});

describe("what a launched agent says it is doing (ADR 0071)", () => {
  it("shows the agent's line with its age under its session, and nothing under another", () => {
    const fetch = vi.spyOn(globalThis, "fetch");
    const now = new Date().toISOString();
    const launch = "6f1c0c1e-0000-4000-8000-000000000009";
    const base = { companion_id: "c1", user: "alice", cwd: "/w/9", source: "hook" as const, status: "working" as const, last_seen: now };
    const launched = issue(9, "web", { sessions: [{ ...base, session_id: "s1", launch_id: launch }, { ...base, session_id: "s2" }] });
    const line = { companion_id: "c1", launch_id: launch, doing: "designing the auth seam", parts: [], reported_at: now };
    renderPanel(overview({ issues: [launched], agent_lines: [line] }), launched);
    const shown = screen.getAllByTestId("agent-line");
    expect(shown).toHaveLength(1);
    expect(shown[0]).toHaveTextContent('"designing the auth seam" · 0s ago');
    fetch.mockRestore();
  });
});

describe("the draft of an issue (ADR 0053)", () => {
  it("shows a Draft section where the plan shows when the issue has a draft, and none without", async () => {
    const fetch = vi.spyOn(globalThis, "fetch").mockImplementation(async () => new Response(JSON.stringify({ reason: "unknown_draft" }), { status: 404 }));
    const draft = { draft_id: "d0000000-0000-4000-8000-000000000001", branch: "issue/12-x", owner: "alice", rev: 2, at: new Date().toISOString(), plan_sha: "p", bundle_hash: "h", live: false };
    const withDraft = issue(12, "web", { draft });
    const { unmount } = render(<IssuePanel overview={overview({ issues: [withDraft] })} me={me} selected={withDraft} selection={null} onSelect={() => {}} onClearSelection={() => {}} onLaunch={() => {}} onPin={() => {}} onUnpin={() => {}} />);
    expect(screen.getByTestId("draft")).toHaveTextContent("Draft · revision 2");
    await screen.findByText(/This draft could not be read/);
    unmount();
    const without = issue(13, "web");
    renderPanel(overview({ issues: [without] }), without);
    expect(screen.queryByTestId("draft")).toBeNull();
    fetch.mockRestore();
  });
});

describe("the plan's room on the issue (ADR 0057)", () => {
  it("shows the draft's room; an issue with neither draft nor plan has its own, read when someone goes to it (ADR 0093)", async () => {
    const fetch = vi.spyOn(globalThis, "fetch").mockImplementation(async () => new Response(JSON.stringify({ repo: "m0x6A/rubato", number: 30, branch: "issue/30-x", messages: [] }), { status: 200 }));
    const draft = { draft_id: "d0000000-0000-4000-8000-000000000030", branch: "issue/30-x", owner: "alice", rev: 1, at: new Date().toISOString(), plan_sha: "p", bundle_hash: "h", live: false };
    const withDraft = issue(30, "web", { draft });
    const { unmount } = render(<IssuePanel overview={overview({ issues: [withDraft] })} me={me} selected={withDraft} selection={null} onSelect={() => {}} onClearSelection={() => {}} onLaunch={() => {}} onPin={() => {}} onUnpin={() => {}} />);
    expect(screen.getByTestId("room")).toHaveTextContent("issue/30-x");
    await waitFor(() => expect(fetch.mock.calls.some((c) => String(c[0]).startsWith("/api/room?"))).toBe(true));
    unmount();
    fetch.mockClear();
    const neither = issue(31, "web");
    renderPanel(overview({ issues: [neither] }), neither);
    expect(screen.queryByTestId("room")).toBeNull();
    expect(fetch.mock.calls.some((c) => String(c[0]).startsWith("/api/room"))).toBe(false);
    fireEvent.click(screen.getByTestId("section-room"));
    expect(await screen.findByTestId("room")).toBeInTheDocument();
    await waitFor(() => expect(fetch.mock.calls.some((c) => String(c[0]).endsWith("&number=31&branch="))).toBe(true));
    fetch.mockRestore();
  });
});

describe("the issue's pull request line (issue #82)", () => {
  it("offers the pull request as a part that leads to its page, and reads nothing itself", async () => {
    const pr = { repo: "m0x6A/rubato", number: 7, branch: "issue/7-x", open: false, draft: false, head_sha: "h7", merged_at: new Date().toISOString(), checks: "green" as const, url: "https://github.com/m0x6A/rubato/pull/7", updated_at: new Date().toISOString() };
    const fetch = vi.spyOn(globalThis, "fetch").mockImplementation(async () => new Response(JSON.stringify({ reason: "unknown_repo" }), { status: 404 }));
    renderPanel(overview({ issues: [issue(7, "web", { pull_request: pr })] }));
    expect(screen.getByTestId("open-pull-view")).toHaveTextContent("Pull request");
    // The pull request reads on a page of its own (issue #382): the panel holds none of it.
    expect(screen.queryByTestId("pull-view")).toBeNull();
    expect(fetch.mock.calls.map((c) => String(c[0]))).not.toContain("/api/pulls/m0x6A/rubato/7");
    fetch.mockRestore();
  });
});
