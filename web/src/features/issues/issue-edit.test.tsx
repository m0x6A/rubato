import { configure, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { IssueChange, IssueDetail } from "../../protocol.ts";
import { IssueDescription } from "./IssueDescription.tsx";

afterEach(() => vi.restoreAllMocks());
configure({ asyncUtilTimeout: 5000 });

const json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
const ISSUE = { repo: "m0x6A/rubato", number: 7 };
const SEEN = "2026-11-30T10:00:00Z";

const detail = (extra: Partial<IssueDetail> = {}): IssueDetail => ({
  issue: ISSUE,
  title: "Close me",
  body: "Old text",
  state: "open",
  labels: [{ name: "bug" }],
  author: "ada",
  url: "https://github.com/m0x6A/rubato/issues/7",
  updated_at: SEEN,
  repo_labels: [{ name: "bug" }, { name: "enhancement" }],
  offer: { can_state: true, can_text: true, can_labels: true, can_comment: true },
  read_at: SEEN,
  pinned: false,
  ...extra,
});

/** A server holding `now`; a PATCH answers with `patch(body)`. Returns the PATCH bodies seen. */
function server(now: () => IssueDetail, patch: (c: IssueChange) => Response) {
  const sent: IssueChange[] = [];
  vi.spyOn(globalThis, "fetch").mockImplementation(async (_input, init) => {
    if (init?.method === "PATCH") {
      const c = JSON.parse(String(init.body)) as IssueChange;
      sent.push(c);
      return patch(c);
    }
    return json(now());
  });
  return sent;
}

async function openForm() {
  fireEvent.click(await screen.findByTestId("issue-edit-open"));
  return screen.getByTestId("issue-edit");
}

describe("editing an issue (issue #384)", () => {
  it("sends only what changed, with the updated_at the person saw, and shows what GitHub answered", async () => {
    const saved = detail({ title: "A better title", labels: [{ name: "bug" }, { name: "enhancement" }], updated_at: "2026-11-30T10:05:00Z" });
    const sent = server(detail, () => json({ detail: saved, still_pinned: false }));
    const onNotice = vi.fn();
    render(<IssueDescription issue={ISSUE} active onNotice={onNotice} />);
    await openForm();
    // Nothing changed yet: nothing to save.
    expect(screen.getByTestId("issue-edit-save")).toBeDisabled();
    fireEvent.change(screen.getByLabelText("Title"), { target: { value: "A better title" } });
    fireEvent.click(screen.getByLabelText("enhancement"));
    fireEvent.click(screen.getByTestId("issue-edit-save"));
    await waitFor(() => expect(screen.queryByTestId("issue-edit")).toBeNull());
    expect(sent).toEqual([{ base_updated_at: SEEN, leave_rubato: false, title: "A better title", labels: ["bug", "enhancement"] }]);
    expect(screen.getByTestId("issue-labels")).toHaveTextContent("enhancement");
    expect(onNotice).toHaveBeenCalledWith("m0x6A/rubato#7 saved on GitHub.");
  });

  it("Cancel sends nothing and shows the issue as it was", async () => {
    const sent = server(detail, () => json({}, 500));
    render(<IssueDescription issue={ISSUE} active />);
    await openForm();
    fireEvent.change(screen.getByLabelText(/^Description/), { target: { value: "Half a thought" } });
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByTestId("issue-edit")).toBeNull();
    expect(await screen.findByTestId("issue-body")).toHaveTextContent("Old text");
    expect(sent).toEqual([]);
  });

  it("an issue changed meanwhile keeps the person's text, shows theirs, and saves from the new state after Look again", async () => {
    let theirs = detail();
    let refuse = true;
    const sent = server(
      () => theirs,
      (c) => (refuse ? json({ reason: "changed_since" }, 409) : json({ detail: detail({ body: c.body ?? "", updated_at: "2026-11-30T10:09:00Z" }), still_pinned: false })),
    );
    render(<IssueDescription issue={ISSUE} active />);
    await openForm();
    fireEvent.change(screen.getByLabelText(/^Description/), { target: { value: "My text" } });
    theirs = detail({ body: "Their text", updated_at: "2026-11-30T10:07:00Z" });
    fireEvent.click(screen.getByTestId("issue-edit-save"));
    expect(await screen.findByTestId("issue-edit-error")).toHaveTextContent("was not saved: Someone changed it since you looked.");
    expect(screen.getByLabelText(/^Description/)).toHaveValue("My text");

    fireEvent.click(screen.getByRole("button", { name: "Look again" }));
    await waitFor(() => expect(screen.queryByTestId("issue-edit-error")).toBeNull());
    expect(screen.getByLabelText(/^Description/)).toHaveValue("My text");
    // What they would overwrite is shown beside their own text.
    expect(screen.getByTestId("issue-edit-theirs")).toHaveTextContent("Their text");
    refuse = false;
    fireEvent.click(screen.getByTestId("issue-edit-save"));
    await waitFor(() => expect(screen.queryByTestId("issue-edit")).toBeNull());
    // The second save starts from what GitHub held when they looked again.
    expect(sent.map((c) => c.base_updated_at)).toEqual([SEEN, "2026-11-30T10:07:00Z"]);
    expect(sent[1]?.body).toBe("My text");
  });

  it("turns off what the person may not change, and offers no Edit when nothing is theirs to change", async () => {
    server(() => detail({ offer: { can_state: true, can_text: false, can_labels: true, can_comment: true, why_not: "no_permission" } }), () => json({}, 500));
    const { unmount } = render(<IssueDescription issue={ISSUE} active />);
    await openForm();
    expect(screen.getByLabelText("Title")).toBeDisabled();
    expect(screen.getByLabelText(/^Description/)).toBeDisabled();
    expect(screen.getByLabelText("enhancement")).toBeEnabled();
    expect(screen.getByTestId("issue-edit-text-off")).toBeInTheDocument();
    unmount();
    vi.restoreAllMocks();

    server(() => detail({ offer: { can_state: false, can_text: false, can_labels: false, can_comment: true, why_not: "no_permission" } }), () => json({}, 500));
    render(<IssueDescription issue={ISSUE} active />);
    await screen.findByTestId("issue-body");
    expect(screen.queryByTestId("issue-edit-open")).toBeNull();
  });
});
