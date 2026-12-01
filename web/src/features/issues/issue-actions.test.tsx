import { configure, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ChangeOffer, IssueChange, IssueChangeResponse, IssueDetail } from "../../protocol.ts";
import { IssueActions } from "./IssueActions.tsx";

afterEach(() => vi.restoreAllMocks());
configure({ asyncUtilTimeout: 5000 });

const now = new Date().toISOString();
const json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
const ISSUE = { repo: "m0x6A/rubato", number: 7 };
const ALL: ChangeOffer = { can_state: true, can_text: true, can_labels: true, can_comment: true };

const answer = (state: "open" | "closed", extra: Partial<IssueChangeResponse> = {}, reason?: string): IssueChangeResponse => ({
  detail: { issue: ISSUE, title: "T", body: "", state, ...(reason ? { state_reason: reason } : {}), labels: [], author: "ada", url: "u", updated_at: now, repo_labels: [], offer: ALL, read_at: now, pinned: false } as IssueDetail,
  still_pinned: false,
  ...extra,
});

/** The bodies of the PATCH requests made. */
function sent(fetch: { mock: { calls: unknown[][] } }): IssueChange[] {
  return fetch.mock.calls
    .map((c) => c[1] as RequestInit | undefined)
    .filter((init) => init?.method === "PATCH")
    .map((init) => JSON.parse(String(init?.body)) as IssueChange);
}

const open = () => fireEvent.click(screen.getByTestId("issue-actions-menu"));

describe("an issue's own menu (issue #384)", () => {
  it("closes an open issue at once, as done, and says so", async () => {
    const fetch = vi.spyOn(globalThis, "fetch").mockImplementation(async () => json(answer("closed", {}, "completed")));
    const onChanged = vi.fn();
    render(<IssueActions issue={ISSUE} closed={false} pinned offer={ALL} baseUpdatedAt={now} onChanged={onChanged} />);
    open();
    expect(screen.queryByTestId("issue-reopen")).toBeNull();
    fireEvent.click(screen.getByTestId("issue-close"));
    await waitFor(() => expect(onChanged).toHaveBeenCalledTimes(1));
    expect(onChanged.mock.calls[0]?.[1]).toBe("close");
    expect(sent(fetch)).toEqual([{ base_updated_at: now, state: "completed", leave_rubato: false }]);
    expect(screen.getByTestId("issue-actions-result")).toHaveTextContent("m0x6A/rubato#7: closed on GitHub.");
  });

  it("offers Reopen on a closed issue, and Remove only while it is still pinned", async () => {
    const fetch = vi.spyOn(globalThis, "fetch").mockImplementation(async () => json(answer("open")));
    const { rerender } = render(<IssueActions issue={ISSUE} closed pinned={false} onChanged={() => {}} />);
    open();
    expect(screen.queryByTestId("issue-close")).toBeNull();
    expect(screen.queryByTestId("issue-remove")).toBeNull();
    fireEvent.click(screen.getByTestId("issue-reopen"));
    await waitFor(() => expect(sent(fetch)).toHaveLength(1));
    expect(sent(fetch)[0]?.state).toBe("open");
    rerender(<IssueActions issue={ISSUE} closed pinned onChanged={() => {}} />);
    open();
    expect(screen.getByTestId("issue-remove")).toHaveTextContent("unpin it here");
  });

  it("Remove asks first, with focus on the way out; Keep it and Escape send nothing", async () => {
    const fetch = vi.spyOn(globalThis, "fetch").mockImplementation(async () => json(answer("closed", {}, "not_planned")));
    const onChanged = vi.fn();
    render(<IssueActions issue={ISSUE} closed={false} pinned onChanged={onChanged} />);
    open();
    fireEvent.click(screen.getByTestId("issue-remove"));
    const ask = screen.getByTestId("issue-remove-confirm");
    expect(ask).toHaveTextContent("closed on GitHub as not planned");
    const keep = screen.getByRole("button", { name: "Keep it" });
    expect(keep).toHaveFocus();
    fireEvent.click(keep);
    expect(screen.queryByTestId("issue-remove-confirm")).toBeNull();

    open();
    fireEvent.click(screen.getByTestId("issue-remove"));
    fireEvent.keyDown(screen.getByRole("button", { name: "Keep it" }), { key: "Escape" });
    expect(screen.queryByTestId("issue-remove-confirm")).toBeNull();
    expect(sent(fetch)).toEqual([]);

    open();
    fireEvent.click(screen.getByTestId("issue-remove"));
    fireEvent.click(screen.getByRole("button", { name: "Remove #7" }));
    await waitFor(() => expect(onChanged).toHaveBeenCalledTimes(1));
    expect(onChanged.mock.calls[0]?.[1]).toBe("remove");
    expect(sent(fetch)).toEqual([{ base_updated_at: new Date(0).toISOString(), state: "not_planned", leave_rubato: true }]);
  });

  it("is off with the reason when the person may not change the issue, and sends nothing", () => {
    const fetch = vi.spyOn(globalThis, "fetch").mockImplementation(async () => json(answer("closed")));
    render(<IssueActions issue={ISSUE} closed={false} pinned offer={{ ...ALL, can_state: false, why_not: "no_permission" }} onChanged={() => {}} />);
    open();
    expect(screen.getByTestId("issue-actions-off")).toHaveTextContent("Your access to this repo does not cover that.");
    for (const id of ["issue-close", "issue-remove"]) {
      expect(screen.getByTestId(id)).toHaveAttribute("aria-disabled", "true");
      fireEvent.click(screen.getByTestId(id));
    }
    expect(screen.queryByTestId("issue-remove-confirm")).toBeNull();
    expect(fetch).not.toHaveBeenCalled();
  });

  it("says why a change was refused, with GitHub's own words when it has them", async () => {
    vi.spyOn(globalThis, "fetch").mockImplementation(async () => json({ reason: "github_refused", status: 403, message: "Resource not accessible by integration" }, 502));
    const onChanged = vi.fn();
    render(<IssueActions issue={ISSUE} closed={false} pinned onChanged={onChanged} />);
    open();
    fireEvent.click(screen.getByTestId("issue-close"));
    expect(await screen.findByTestId("issue-actions-result")).toHaveTextContent("m0x6A/rubato#7 was not changed: GitHub refused. Resource not accessible by integration");
    expect(onChanged).not.toHaveBeenCalled();
  });

  it("says when the issue is closed but still pinned, so Remove can be finished", async () => {
    vi.spyOn(globalThis, "fetch").mockImplementation(async () => json(answer("closed", { still_pinned: true }, "not_planned")));
    render(<IssueActions issue={ISSUE} closed={false} pinned onChanged={() => {}} />);
    open();
    fireEvent.click(screen.getByTestId("issue-remove"));
    fireEvent.click(screen.getByTestId("issue-remove-do"));
    expect(await screen.findByTestId("issue-actions-result")).toHaveTextContent("its pins could not be removed here. Choose Remove again.");
  });

  it("on a row of not-pinned issues it closes as done or as not planned, with no Remove", async () => {
    const fetch = vi.spyOn(globalThis, "fetch").mockImplementation(async () => json(answer("closed", {}, "not_planned")));
    render(<IssueActions issue={ISSUE} closed={false} pinned={false} button="Close" remove={false} onChanged={() => {}} />);
    open();
    expect(screen.queryByTestId("issue-remove")).toBeNull();
    expect(screen.getByTestId("issue-close")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("issue-close-not-planned"));
    await waitFor(() => expect(sent(fetch)).toHaveLength(1));
    expect(sent(fetch)[0]).toMatchObject({ state: "not_planned", leave_rubato: false });
  });
});
