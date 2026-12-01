import { configure, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { IssueDetail } from "../../protocol.ts";
import { IssueDescription } from "./IssueDescription.tsx";

afterEach(() => vi.restoreAllMocks());
configure({ asyncUtilTimeout: 5000 });

const now = new Date().toISOString();
const json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
const ISSUE = { repo: "m0x6A/rubato", number: 7 };

const detail = (extra: Partial<IssueDetail> = {}): IssueDetail => ({
  issue: ISSUE,
  title: "Close me",
  body: "## Summary\n\n- one\n- two\n\n<b>not markup</b>",
  state: "open",
  labels: [{ name: "bug", color: "d73a4a" }, { name: "plain" }],
  author: "ada",
  url: "https://github.com/m0x6A/rubato/issues/7",
  updated_at: now,
  repo_labels: [],
  offer: { can_state: true, can_text: true, can_labels: true, can_comment: true },
  read_at: now,
  pinned: false,
  ...extra,
});

describe("an issue's description (issue #384)", () => {
  it("is not read until its part is shown, then once", async () => {
    const fetch = vi.spyOn(globalThis, "fetch").mockImplementation(async () => json(detail()));
    const { rerender } = render(<IssueDescription issue={ISSUE} active={false} />);
    expect(fetch).not.toHaveBeenCalled();
    expect(screen.getByTestId("issue-description")).toHaveAttribute("aria-busy", "true");

    rerender(<IssueDescription issue={ISSUE} active />);
    await screen.findByTestId("issue-body");
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(String(fetch.mock.calls[0]?.[0])).toContain("/issues/m0x6A/rubato/7");
    // Hidden again, it is not read again; shown again, neither.
    rerender(<IssueDescription issue={ISSUE} active={false} />);
    rerender(<IssueDescription issue={ISSUE} active />);
    expect(fetch).toHaveBeenCalledTimes(1);
  });

  it("renders the Markdown, shows HTML as text, and lists labels, author and state", async () => {
    vi.spyOn(globalThis, "fetch").mockImplementation(async () => json(detail()));
    render(<IssueDescription issue={ISSUE} active />);
    const body = await screen.findByTestId("issue-body");
    await waitFor(() => expect(body.querySelector("h2")).toHaveTextContent("Summary"));
    expect(body.querySelectorAll("li")).toHaveLength(2);
    expect(body.querySelector("b")).toBeNull();
    expect(body).toHaveTextContent("<b>not markup</b>");
    const labels = screen.getByTestId("issue-labels");
    expect(labels).toHaveTextContent("bug");
    expect(labels.querySelectorAll(".label-dot")).toHaveLength(1);
    expect(screen.getByTestId("issue-github-state")).toHaveTextContent("open");
    expect(screen.getByTestId("issue-description")).toHaveTextContent("ada");
    expect(screen.getByRole("link", { name: /comments on GitHub/ })).toHaveAttribute("href", "https://github.com/m0x6A/rubato/issues/7");
  });

  it("says when there is no description, and how a closed issue was closed", async () => {
    vi.spyOn(globalThis, "fetch").mockImplementation(async () => json(detail({ body: " ", labels: [], state: "closed", state_reason: "not_planned" })));
    render(<IssueDescription issue={ISSUE} active />);
    expect(await screen.findByTestId("issue-no-body")).toHaveTextContent("No description.");
    expect(screen.queryByTestId("issue-labels")).toBeNull();
    expect(screen.getByTestId("issue-github-state")).toHaveTextContent("closed · not planned");
  });

  it("says why a read failed and reads again on Try again", async () => {
    let fail = true;
    const fetch = vi.spyOn(globalThis, "fetch").mockImplementation(async () => (fail ? json({ reason: "github_failed" }, 502) : json(detail())));
    render(<IssueDescription issue={ISSUE} active />);
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not read m0x6A/rubato#7: Rubato could not reach GitHub in time.");
    fail = false;
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await screen.findByTestId("issue-body");
    expect(fetch).toHaveBeenCalledTimes(2);
  });

  it("reads again when GitHub's side of the issue changed", async () => {
    const fetch = vi.spyOn(globalThis, "fetch").mockImplementation(async () => json(detail()));
    const { rerender } = render(<IssueDescription issue={ISSUE} active refreshKey="open:a" />);
    await screen.findByTestId("issue-body");
    rerender(<IssueDescription issue={ISSUE} active refreshKey="closed:a" />);
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(2));
  });

  it("does not read again when the overview only catches up with what was read", async () => {
    // The overview learns the title after the first read started: it now says what GitHub
    // said, so nothing changed on GitHub's side.
    let answer: (r: Response) => void = () => {};
    const fetch = vi.spyOn(globalThis, "fetch").mockImplementation(() => new Promise<Response>((r) => (answer = r)));
    const { rerender } = render(<IssueDescription issue={ISSUE} active refreshKey="open:" />);
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(1));
    rerender(<IssueDescription issue={ISSUE} active refreshKey="open:Close me" />);
    answer(json(detail()));
    await screen.findByTestId("issue-body");
    rerender(<IssueDescription issue={ISSUE} active refreshKey="open:Close me" />);
    await new Promise((r) => setTimeout(r, 50));
    expect(fetch).toHaveBeenCalledTimes(1);
  });

  it("reads once more when GitHub's side changed while a read ran", async () => {
    const answers: ((r: Response) => void)[] = [];
    const fetch = vi.spyOn(globalThis, "fetch").mockImplementation(() => new Promise<Response>((r) => answers.push(r)));
    const { rerender } = render(<IssueDescription issue={ISSUE} active refreshKey="open:Close me" />);
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(1));
    rerender(<IssueDescription issue={ISSUE} active refreshKey="closed:Close me" />);
    answers[0]?.(json(detail()));
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(2));
    answers[1]?.(json(detail({ state: "closed" })));
    await new Promise((r) => setTimeout(r, 50));
    expect(fetch).toHaveBeenCalledTimes(2);
  });
});
