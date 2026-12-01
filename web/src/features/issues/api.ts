import type { IssueChange, IssueChangeResponse, IssueComment, IssueCommentResponse, IssueDetail, IssueRef } from "../../protocol.ts";
import { ApiError, failureText, request } from "../../shared/api.ts";
import { scoped } from "../../shared/workspace.ts";

const path = (i: IssueRef) => scoped(`/api/issues/${i.repo.split("/").map(encodeURIComponent).join("/")}/${i.number}`);

/** An issue read from GitHub when someone opens it (ADR 0092), map-scoped. */
export const issuesApi = {
  view: (issue: IssueRef) => request<IssueDetail>("GET", path(issue)),
  /** Change it as yourself: close, reopen, remove. The answer is the issue as GitHub left it. */
  change: (issue: IssueRef, change: IssueChange) => request<IssueChangeResponse>("PATCH", path(issue), change),
  /** Comment as yourself, at most once per `request_id`. */
  comment: (issue: IssueRef, comment: IssueComment) => request<IssueCommentResponse>("POST", `${path(issue)}/comments`, comment),
};

/** Why an issue could not be read, or why a change to it is off or was refused, in words. */
export const WHY_NOT: Record<string, string> = {
  needs_github_authorization: "Rubato cannot act as you yet: log in again to authorise it.",
  no_permission: "Your access to this repo does not cover that.",
  invalid: "That change cannot be sent as it is.",
  changed_since: "Someone changed it since you looked.",
  github_refused: "GitHub refused.",
  github_failed: "Rubato could not reach GitHub in time.",
  unknown_repo: "This repo is not in the map, or the App does not cover it.",
  no_issue: "GitHub has no such issue.",
};

/** The refusal of a failed call: its reason and GitHub's message, when the server sent them. */
export function refusalOf(e: unknown): { reason: string | null; text: string } {
  if (!(e instanceof ApiError)) {
    return { reason: null, text: failureText(e) };
  }
  try {
    const v = JSON.parse(e.message) as { reason?: unknown; message?: unknown };
    const reason = typeof v.reason === "string" ? v.reason : null;
    const message = typeof v.message === "string" ? v.message : null;
    const words = reason ? (WHY_NOT[reason] ?? reason) : e.message;
    return { reason, text: message ? `${words} ${message}` : words };
  } catch {
    return { reason: null, text: e.message };
  }
}
