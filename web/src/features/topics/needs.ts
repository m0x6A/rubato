import type { IssueRef, IssueSummary, Me, Overview, Topic, TopicsView } from "../../protocol.ts";
import { isFinished } from "../../shared/finished.ts";
import { issueKey } from "../../shared/format.ts";
import type { View } from "../../shared/route.ts";
import { same, waitsOn } from "./context.ts";

/** One thing that waits for a person: what, since when, and where it is dealt with. */
export interface Need {
  key: string;
  /** The issue or seam it is about, in words. */
  about: string;
  /** What is wanted of the person, a sentence. */
  says: string;
  at: string;
  /** The button's words, and where it leads. */
  action: string;
  to: View;
  /** Dealt with on the spot, by its card. */
  topic?: Topic;
}

export interface Needs {
  /** Waits for this person and nobody else can take it off them. */
  you: Need[];
  /** Any member may do it. */
  anyone: Need[];
  /** What this person raised that waits for others: nothing to do, and worth knowing. */
  others: Need[];
}

const NONE: Needs = { you: [], anyone: [], others: [] };

const issueAt = (issue: IssueRef, section: "overview" | "plan" | "room" | "sessions"): View => ({ view: "issue", issue, section, from: "needs-you" });

/** Where a topic is read in its place: its draft, its issue's room, its seam or part, the goals. */
export function placeOf(t: Topic): View {
  if (t.issue) {
    return issueAt(t.issue, t.draft ? "plan" : "room");
  }
  return t.kind === "goal" ? { view: "issues", list: "goals" } : { view: "map" };
}

/** Whether a plan waits for a person: reviewed, not approved as it is, and nobody asked for changes. */
export function awaitsApproval(i: IssueSummary, topics: Topic[]): boolean {
  if (isFinished(i) || !i.review || !(i.draft || i.plan) || i.approval?.version === "current" || i.pull_request?.open) {
    return false;
  }
  return !topics.some((t) => t.kind === "changes" && t.state === "open" && t.issue && issueKey(t.issue) === issueKey(i.issue));
}

function topicSays(t: Topic, me: string): string {
  const agent = t.launch_id ? "'s agent" : "";
  const mine = same(t.asked_by, me);
  switch (t.kind) {
    case "question":
      if (t.state === "settled") {
        return `${t.outcome?.by ?? "Someone"} answered your agent. It has not been told yet.`;
      }
      return mine ? (t.launch_id ? "Your agent asks." : "You asked, and nobody else is asked.") : `${t.asked_by}${agent} asks you.`;
    case "changes":
      // Waits for the draft's owner although it is to check: whoever asked has left the team.
      if (!mine && t.to_check) {
        return `${t.asked_by} asked for these changes and has left the team. Are they made?`;
      }
      return mine ? `${t.made_at ? `${t.asked_of?.[0] ?? "The owner"} says these changes are made.` : "The draft changed since you asked for this."} Look again.` : `${t.asked_by} asks for changes to your draft.`;
    case "review":
      return mine ? "You asked for a look, and nobody else is asked." : `${t.asked_by} asks you to look at the draft.`;
    case "agreement":
      return `${t.asked_by} proposes this for the seam. You are asked to agree.`;
    case "goal":
      return "";
  }
}

/** What came back to the person who raised it: how it ended, or a reply. */
function newsSays(t: Topic): string {
  const o = t.outcome;
  if (o && o.at === t.news_at) {
    switch (t.kind) {
      case "question":
        return `${o.by} answered your question.`;
      case "review":
        return `${o.by} looked at the draft you asked about.`;
      case "changes":
        return `${o.by} settled the changes you asked for.`;
      case "agreement":
        return "Everyone agreed to this.";
      case "goal":
        return `${o.by} says your goal is reached.`;
    }
  }
  const last = (t.replies ?? []).filter((r) => r.at === t.news_at).at(-1);
  return `${last?.author ?? "Someone"} replied to you.`;
}

/**
 * What waits for `me` (ADR 0093), from the topics and the overview: derived on every render, like
 * progress, so it is never out of step with either. Oldest first: who has waited longest.
 */
export function needsOf(view: TopicsView | null, overview: Overview | null, me: Me | null): Needs {
  if (!view || !overview || !me) {
    return NONE;
  }
  const you: Need[] = [];
  const anyone: Need[] = [];
  const titleOf = (i: IssueRef) => overview.issues.find((x) => issueKey(x.issue) === issueKey(i))?.title ?? issueKey(i);
  const others: Need[] = [];
  for (const t of view.topics) {
    const row = { about: t.issue ? titleOf(t.issue) : (t.part ?? (t.kind === "goal" ? "Goal" : "")), action: "Open", to: placeOf(t), topic: t };
    if (waitsOn(t, me.login)) {
      you.push({ ...row, key: `topic:${t.id}`, says: topicSays(t, me.login), at: t.outcome?.at ?? t.at });
    } else if (t.news_at && same(t.asked_by, me.login)) {
      you.push({ ...row, key: `news:${t.id}:${t.news_at}`, says: newsSays(t), at: t.news_at });
    } else if (t.state === "open" && t.kind !== "goal" && same(t.asked_by, me.login) && (t.waits_for ?? []).length > 0) {
      others.push({ ...row, key: `others:${t.id}`, says: `Waits for ${(t.waits_for ?? []).join(", ")}.`, at: t.at });
    }
  }
  for (const c of view.calls ?? []) {
    const issue = { repo: c.room.repo, number: c.room.number };
    you.push({ key: `call:${c.request.id}`, about: titleOf(issue), says: `${c.request.requested_by} asks you to call your agent into the room.`, at: c.request.at, action: "Open the room", to: issueAt(issue, "room") });
  }
  for (const u of view.unread ?? []) {
    const issue = { repo: u.room.repo, number: u.room.number };
    const n = u.count === 1 ? "1 new message" : `${u.count} new messages`;
    you.push({ key: `room:${issueKey(issue)}:${u.room.branch}:${u.last_at}`, about: titleOf(issue), says: `${n} in the room, the last from ${u.last_author}.`, at: u.last_at, action: "Read", to: issueAt(issue, "room") });
  }
  const alone = view.members.length <= 1;
  for (const i of overview.issues) {
    if (awaitsApproval(i, view.topics)) {
      const who = i.draft ? (same(i.draft.owner, me.login) ? "Your plan" : `${i.draft.owner}'s plan`) : "The plan";
      const need: Need = { key: `plan:${issueKey(i.issue)}:${i.draft?.rev ?? i.plan?.git_ref ?? ""}`, about: titleOf(i.issue), says: `${who} is reviewed and waits for approval.`, at: i.review?.created_at ?? i.progress.last_seen, action: "Review plan", to: issueAt(i.issue, "plan") };
      (alone ? you : anyone).push(need);
      continue;
    }
    if (isFinished(i)) {
      continue;
    }
    // A session that asked something, or whose draft waits for a person, says so above.
    const asked = view.topics.some((t) => t.state === "open" && t.issue && issueKey(t.issue) === issueKey(i.issue));
    const mine = (i.sessions ?? []).find((s) => s.launch_id && same(s.user, me.login) && s.status === "blocked");
    if (mine && !asked) {
      you.push({ key: `session:${mine.launch_id}`, about: titleOf(i.issue), says: `Your session is blocked${i.progress.reason ? `: ${i.progress.reason}` : "."}`, at: mine.last_seen, action: "Open session", to: issueAt(i.issue, "sessions") });
    }
  }
  const oldest = (a: Need, b: Need) => a.at.localeCompare(b.at);
  return { you: you.sort(oldest), anyone: anyone.sort(oldest), others: others.sort(oldest) };
}
