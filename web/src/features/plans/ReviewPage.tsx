import { useEffect, useState } from "react";
import type { IssueRef, IssueSummary, SessionLogEntry } from "../../protocol.ts";
import { issueKey, relative } from "../../shared/format.ts";
import { chatApi } from "../chat/index.ts";
import { PlanText } from "./PlanText.tsx";

/** A `Review:` reply and whose agent wrote it. */
export interface Review {
  entry: SessionLogEntry;
  /** The person whose launched session replied. */
  owner: string;
}

/** The launched sessions of an issue, each once: their logs hold the reviews. */
export function reviewLaunches(issue: IssueSummary): { launch: string; owner: string }[] {
  const seen = new Map<string, string>();
  for (const s of issue.sessions ?? []) {
    if (s.launch_id && !seen.has(s.launch_id)) {
      seen.set(s.launch_id, s.user);
    }
  }
  return [...seen].map(([launch, owner]) => ({ launch, owner }));
}

/** Every `Review:` reply in the logs, the newest first. */
export function reviewsOf(logs: { owner: string; entries: SessionLogEntry[] }[]): Review[] {
  return logs
    .flatMap((l) => l.entries.filter((e) => e.kind === "review").map((entry) => ({ entry, owner: l.owner })))
    .sort((a, b) => b.entry.at.localeCompare(a.entry.at));
}

function useReviews(issue: IssueSummary | null): Review[] | null {
  const launches = issue ? reviewLaunches(issue) : [];
  const key = launches.map((l) => `${l.launch} ${l.owner}`).join(",");
  const [found, setFound] = useState<{ key: string; reviews: Review[] } | null>(null);
  useEffect(() => {
    let current = true;
    const asked = key ? key.split(",").map((k) => k.split(" ") as [string, string]) : [];
    // A log that cannot be read holds no review to show; the others still do.
    Promise.all(asked.map(([launch, owner]) => chatApi.log(launch).then((l: { entries: SessionLogEntry[] }) => ({ owner, entries: l.entries }), () => ({ owner, entries: [] as SessionLogEntry[] })))).then((logs) => {
      if (current) {
        setFound({ key, reviews: reviewsOf(logs) });
      }
    });
    return () => {
      current = false;
    };
  }, [key]);
  return found?.key === key ? found.reviews : null;
}

function When({ at }: { at: string }) {
  return (
    <time dateTime={at} title={new Date(at).toLocaleString()}>
      {relative(at)}
    </time>
  );
}

interface Props {
  issueRef: IssueRef;
  /** The issue as the overview has it, or null when Rubato does not track it here. */
  issue: IssueSummary | null;
  onBack: () => void;
}

/**
 * The agent's design review as a page of its own (issue #380): its newest `Review:` reply laid
 * out as a document, Markdown rendered under the rules of plan text (ADR 0079), the raw text one
 * click away. Reading is all there is to do here; approving is back on the plan.
 */
export function ReviewPage({ issueRef, issue, onBack }: Props) {
  const reviews = useReviews(issue);
  const [newest, ...earlier] = reviews ?? [];
  return (
    <section className="review-page" data-testid="review-page" aria-label={`Design review of ${issueKey(issueRef)}`}>
      <p>
        <button type="button" onClick={onBack}>
          ← the plan
        </button>
      </p>
      <h2>
        Design review <span className="muted">{issueKey(issueRef)}{issue?.title ? ` · ${issue.title}` : ""}</span>
      </h2>
      {!issue ? (
        <p className="muted">{issueKey(issueRef)} is not among the issues Rubato tracks in this workspace.</p>
      ) : reviews === null ? (
        <p className="muted">Reading the review…</p>
      ) : !newest ? (
        <p className="muted" data-testid="review-none">
          The agent has not replied with a Review: yet.
        </p>
      ) : (
        <>
          <p className="muted" data-testid="review-by">
            By {newest.owner}&apos;s agent, <When at={newest.entry.at} />
          </p>
          <PlanText path="review.md" text={newest.entry.text} />
          {earlier.length > 0 && (
            <details className="fold" data-testid="review-earlier">
              <summary>
                {earlier.length} earlier review{earlier.length === 1 ? "" : "s"}
              </summary>
              {earlier.map((r) => (
                <details key={`${r.entry.session_id} ${r.entry.prompt_id}`} className="fold">
                  <summary>
                    By {r.owner}&apos;s agent, <When at={r.entry.at} />: {r.entry.text.split("\n")[0]}
                  </summary>
                  <PlanText path="review.md" text={r.entry.text} />
                </details>
              ))}
            </details>
          )}
        </>
      )}
    </section>
  );
}
