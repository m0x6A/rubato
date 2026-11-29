/**
 * The workflow runs of the pull requests on screen (issue #373, ADR 0091): asked for only while
 * the view is mounted and the tab is visible, at most four at a time. A pull request is asked
 * again when its head or folded checks change, every 20 s while its answer has an unfinished
 * run, and every 300 s otherwise (a run again at the same head, where the checks are not read
 * again). A failed read is tried again after a minute.
 */
import { useEffect, useRef, useState } from "react";
import type { OpenPull, PullRuns } from "../../protocol.ts";
import { pullsApi } from "../pulls/index.ts";
import { asksForRuns, pullKey } from "./rows.ts";

export interface RunsState {
  runs: PullRuns | null;
  /** The last read failed: the line falls back to the folded checks and says so. */
  failed: boolean;
}

export const ASK_UNFINISHED_MS = 20_000;
export const ASK_FINISHED_MS = 300_000;
export const ASK_AFTER_FAILURE_MS = 60_000;
export const AT_ONCE = 4;
const TICK_MS = 5_000;

interface Entry extends RunsState {
  /** The head and checks it was asked at. */
  token: string;
  askedAt: number;
  inFlight: boolean;
}

const tokenOf = (p: OpenPull): string => `${p.head_sha} ${p.checks ?? ""}`;

/** When an entry is due again, in ms after it was asked. */
export function askAgainAfter(e: RunsState): number {
  if (e.failed) {
    return ASK_AFTER_FAILURE_MS;
  }
  return (e.runs?.runs ?? []).some((r) => r.status !== "completed") ? ASK_UNFINISHED_MS : ASK_FINISHED_MS;
}

export function useRuns(pulls: OpenPull[]): Map<string, RunsState> {
  const entries = useRef(new Map<string, Entry>());
  const wanted = useRef<OpenPull[]>([]);
  wanted.current = pulls.filter(asksForRuns);
  const [, setVersion] = useState(0);
  // What is asked for, as a string: the effect below runs again only when it changes.
  const signature = wanted.current.map((p) => `${pullKey(p)} ${tokenOf(p)}`).join("|");

  useEffect(() => {
    let alive = true;
    const pump = () => {
      if (!alive || document.visibilityState === "hidden") {
        return;
      }
      const now = Date.now();
      let flying = [...entries.current.values()].filter((e) => e.inFlight).length;
      for (const p of wanted.current) {
        if (flying >= AT_ONCE) {
          break;
        }
        const key = pullKey(p);
        const token = tokenOf(p);
        const had = entries.current.get(key);
        if (had?.inFlight || (had && had.token === token && now - had.askedAt < askAgainAfter(had))) {
          continue;
        }
        // The last answer stays on screen while the next one is read.
        const entry: Entry = { runs: had?.runs ?? null, failed: false, token, askedAt: now, inFlight: true };
        entries.current.set(key, entry);
        flying += 1;
        void pullsApi
          .runs(p.repo, p.number)
          .then(
            (runs) => {
              entry.runs = runs;
            },
            () => {
              entry.failed = true;
            },
          )
          .finally(() => {
            entry.inFlight = false;
            if (alive) {
              setVersion((v) => v + 1);
              pump();
            }
          });
      }
    };
    pump();
    const timer = window.setInterval(pump, TICK_MS);
    document.addEventListener("visibilitychange", pump);
    return () => {
      alive = false;
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", pump);
    };
  }, [signature]);

  return entries.current;
}
