/**
 * The rows of the Status view (issue #373), from the overview alone: one per open issue Rubato
 * tracks, with every open pull request of it, and one per open pull request that belongs to no
 * open tracked issue. Every open pull request is in exactly one row.
 *
 * *Failed* has one source: a pull request's folded checks are red. The mark, the order and the
 * nav entry's count all read it, so they agree and need no request.
 */
import type { IssueSummary, OpenPull, Overview } from "../../protocol.ts";
import { openIssues } from "../../shared/finished.ts";
import { issueKey } from "../../shared/format.ts";

/** How a pull request stands, from its folded checks; `waiting` is "not read yet". */
export type Mark = "failed" | "running" | "waiting" | "passed";

export interface StatusRow {
  key: string;
  /** The open tracked issue, or null for a pull request that belongs to none. */
  issue: IssueSummary | null;
  /** Its open pull requests, the worst first; never empty. */
  pulls: OpenPull[];
  mark: Mark;
}

export interface StatusRows {
  rows: StatusRow[];
  /** Open tracked issues with no open pull request, in number order. */
  withoutPull: IssueSummary[];
}

const RANK: Record<Mark, number> = { failed: 0, running: 1, waiting: 2, passed: 3 };

export function markOf(pull: OpenPull): Mark {
  switch (pull.checks) {
    case "red":
      return "failed";
    case "pending":
      return "running";
    case "green":
    case "none":
      return "passed";
    default:
      return "waiting";
  }
}

export const pullKey = (p: { repo: string; number: number }): string => `${p.repo}#${p.number}`;

const worstFirst = (a: OpenPull, b: OpenPull): number => RANK[markOf(a)] - RANK[markOf(b)] || b.updated_at.localeCompare(a.updated_at) || a.number - b.number;

export function statusRows(overview: Overview): StatusRows {
  const open = openIssues(overview);
  const byIssue = new Map(open.map((i) => [issueKey(i.issue), [] as OpenPull[]]));
  const loose: OpenPull[] = [];
  for (const p of (overview.pulls ?? []).flatMap((r) => r.pulls ?? [])) {
    const own = p.issue ? byIssue.get(issueKey(p.issue)) : undefined;
    (own ?? loose).push(p);
  }
  const rows: StatusRow[] = [];
  const withoutPull: IssueSummary[] = [];
  for (const i of open) {
    const pulls = (byIssue.get(issueKey(i.issue)) ?? []).sort(worstFirst);
    const first = pulls[0];
    if (first) {
      rows.push({ key: issueKey(i.issue), issue: i, pulls, mark: markOf(first) });
    } else {
      withoutPull.push(i);
    }
  }
  for (const p of loose) {
    rows.push({ key: `pull ${pullKey(p)}`, issue: null, pulls: [p], mark: markOf(p) });
  }
  rows.sort((a, b) => RANK[a.mark] - RANK[b.mark] || (b.pulls[0]?.updated_at ?? "").localeCompare(a.pulls[0]?.updated_at ?? "") || a.key.localeCompare(b.key));
  withoutPull.sort((a, b) => a.issue.repo.localeCompare(b.issue.repo) || a.issue.number - b.issue.number);
  return { rows, withoutPull };
}

/** How many rows have failed: what the nav entry counts. */
export function failedCount(overview: Overview): number {
  return statusRows(overview).rows.filter((r) => r.mark === "failed").length;
}

/** Whether a pull request's runs are worth asking for: a green one says all there is to say. */
export function asksForRuns(pull: OpenPull): boolean {
  return markOf(pull) !== "passed";
}
