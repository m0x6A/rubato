import { configure, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { IssueComment } from "../../protocol.ts";
import { IssueCommentBox } from "./IssueCommentBox.tsx";

afterEach(() => vi.restoreAllMocks());
configure({ asyncUtilTimeout: 5000 });

const json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
const ISSUE = { repo: "m0x6A/rubato", number: 7 };

function server(answers: Response[]) {
  const sent: IssueComment[] = [];
  vi.spyOn(globalThis, "fetch").mockImplementation(async (_i, init) => {
    sent.push(JSON.parse(String(init?.body)) as IssueComment);
    return answers.shift() ?? json({}, 500);
  });
  return sent;
}

const type = (text: string) => fireEvent.change(screen.getByLabelText("Comment on m0x6A/rubato#7"), { target: { value: text } });
const press = () => fireEvent.click(screen.getByTestId("issue-comment-send"));

describe("commenting on an issue (issue #384)", () => {
  it("posts as yourself, links to the comment, and the next press is a new comment", async () => {
    const sent = server([json({ state: "posted", url: "https://github.com/m0x6A/rubato/issues/7#issuecomment-1" }), json({ state: "posted", url: "u2" })]);
    render(<IssueCommentBox issue={ISSUE} />);
    expect(screen.getByTestId("issue-comment-send")).toBeDisabled();
    type("Looks right.");
    press();
    expect(await screen.findByTestId("issue-comment-said")).toHaveTextContent("Posted on GitHub.");
    expect(screen.getByRole("link", { name: /See it/ })).toHaveAttribute("href", "https://github.com/m0x6A/rubato/issues/7#issuecomment-1");
    expect(screen.getByLabelText("Comment on m0x6A/rubato#7")).toHaveValue("");
    type("And more.");
    press();
    await waitFor(() => expect(sent).toHaveLength(2));
    expect(sent[0]?.body).toBe("Looks right.");
    expect(sent[0]?.request_id).not.toBe(sent[1]?.request_id);
  });

  it("a retry after a failure keeps the id of that press and the text", async () => {
    const sent = server([json({ reason: "github_failed" }, 502), json({ state: "posted", url: "u" })]);
    render(<IssueCommentBox issue={ISSUE} />);
    type("Once only.");
    press();
    expect(await screen.findByTestId("issue-comment-error")).toHaveTextContent("Not posted: Rubato could not reach GitHub in time.");
    expect(screen.getByLabelText("Comment on m0x6A/rubato#7")).toHaveValue("Once only.");
    press();
    await screen.findByTestId("issue-comment-said");
    expect(sent.map((c) => c.request_id)).toEqual([sent[0]?.request_id, sent[0]?.request_id]);
  });

  it("says when GitHub did not answer, so the person looks before posting again", async () => {
    server([json({ state: "opening" }, 202)]);
    render(<IssueCommentBox issue={ISSUE} />);
    type("Maybe.");
    press();
    expect(await screen.findByTestId("issue-comment-said")).toHaveTextContent("it may be there. Look on GitHub before posting it again.");
  });
});
