/**
 * What one pull request's line says about its workflow runs (issue #373): the first run that
 * failed with the job and step it failed at, else the first one still running with the step it
 * is on, else the folded checks in words.
 */
import type { OpenPull, PullRuns, WorkflowRun } from "../../protocol.ts";
import { markOf } from "./rows.ts";

export interface RunLine {
  /** The sentence, without the pull request's number. */
  text: string;
  /** Where on GitHub it leads: the job, else the run. */
  href: string | null;
  /** Failed runs beyond the one named. */
  moreFailed: number;
  /** A step in progress was read: its age is always worth showing. */
  running: boolean;
  /** Nothing beyond the folded checks, which the line's badge already says. */
  plain: boolean;
}

const failed = (r: WorkflowRun): boolean => r.status === "completed" && !["success", "neutral", "skipped"].includes(r.conclusion ?? "");
const unfinished = (r: WorkflowRun): boolean => r.status !== "completed";

const CHECKS: Record<string, string> = { failed: "checks red", running: "checks running", passed: "checks green", waiting: "checks not read yet" };

function words(c: string | null | undefined): string {
  switch (c) {
    case "timed_out":
      return "timed out";
    case "cancelled":
      return "was cancelled";
    default:
      return "failed";
  }
}

/** The folded checks in words, before any runs are read or when there are none to name. */
export function checksLine(pull: OpenPull): string {
  return pull.checks === "none" ? "no checks" : (CHECKS[markOf(pull)] as string);
}

export function runLine(pull: OpenPull, runs: PullRuns | null): RunLine {
  const plain: RunLine = { text: checksLine(pull), href: null, moreFailed: 0, running: false, plain: true };
  // An answer for another head says nothing about this one.
  if (!runs || runs.head_sha !== pull.head_sha) {
    return plain;
  }
  const all = runs.runs ?? [];
  const bad = all.filter(failed);
  const first = bad[0];
  if (first) {
    const at = first.at;
    const where = at ? ` at ${at.job}${at.step ? ` › ${at.step}` : ""}` : "";
    return { text: `${first.name} ${words(first.conclusion)}${where}`, href: at?.url || first.url || null, moreFailed: bad.length - 1 + (at?.more_failed ?? 0), running: false, plain: false };
  }
  const going = all.find(unfinished);
  if (going) {
    const at = going.at;
    if (!at) {
      return { text: `${going.name} ${going.status === "in_progress" ? "running" : "waiting to start"}`, href: going.url || null, moreFailed: 0, running: true, plain: false };
    }
    const count = at.step_number && at.steps_total ? `, step ${at.step_number} of ${at.steps_total}` : "";
    const step = at.step ? ` ${at.step}` : "";
    return { text: `${going.name}: ${at.job}${count}${step}`, href: at.url || going.url || null, moreFailed: at.more_failed ?? 0, running: true, plain: false };
  }
  // The runs read say nothing failed or runs, and the folded checks say otherwise: a check from
  // another CI, or checks not read again since a run passed (ADR 0034). Say both.
  if (all.length > 0 && markOf(pull) !== "passed") {
    return { ...plain, text: "workflow runs passed", plain: false };
  }
  return plain;
}
