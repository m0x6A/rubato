import type { IssueRef, OpenPull, Overview } from "../../protocol.ts";
import { STATE_LABEL, issueKey, relative } from "../../shared/format.ts";
import { runLine } from "./line.ts";
import { type Mark, markOf, pullKey, statusRows } from "./rows.ts";
import { type RunsState, useRuns } from "./useRuns.ts";

interface Props {
  overview: Overview;
  onOpenIssue: (issue: IssueRef) => void;
  onOpenPull: (repo: string, number: number) => void;
}

/** The mark's badge, from the colours the badges already have; the word is the signal. */
const MARK: Record<Mark, { cls: string; word: string }> = {
  failed: { cls: "badge blocked", word: "failed" },
  running: { cls: "badge working", word: "running" },
  waiting: { cls: "badge unknown", word: "not read yet" },
  passed: { cls: "badge done", word: "passed" },
};

/** A reading this old says so even when nothing in it is running. */
const OLD_MS = 5 * 60_000;

function PullLine({ pull, state, onOpen }: { pull: OpenPull; state: RunsState | undefined; onOpen: () => void }) {
  const mark = MARK[pull.checks === "none" ? "waiting" : markOf(pull)];
  const line = runLine(pull, state?.runs ?? null);
  const read = state?.runs && state.runs.head_sha === pull.head_sha ? state.runs.read_at : null;
  const showAge = read !== null && (line.running || Date.now() - Date.parse(read) > OLD_MS);
  return (
    <div className="status-pull" data-testid={`status-pull-${pull.number}`}>
      <span className={mark.cls}>{pull.checks === "none" ? "no checks" : mark.word}</span>{" "}
      <button type="button" className="link" onClick={onOpen} title={pull.title}>
        PR #{pull.number}
      </button>
      {pull.draft && (
        <>
          {" "}
          <span className="badge draft-badge">draft</span>
        </>
      )}{" "}
      {/* The badge already says what the folded checks say: words only when the runs add some. */}
      {line.plain ? null : line.href && /^https?:\/\//.test(line.href) ? (
        <a href={line.href} target="_blank" rel="noreferrer" title="Opens the job on GitHub">
          {line.text} ↗
        </a>
      ) : (
        <span>{line.text}</span>
      )}
      {line.moreFailed > 0 && <span className="muted"> · +{line.moreFailed} more failed</span>}
      {showAge && read && <span className="muted"> · read {relative(read)}</span>}
      {state?.failed && <span className="muted"> · could not read runs</span>}
    </div>
  );
}

/**
 * The Status view (issue #373): what is failing, and where each piece of work is right now.
 * One row per open issue with its pull requests and the workflow step each is on; failed rows
 * first. Nothing to do here but look and go: the issue and the pull request open in Rubato, the
 * job on GitHub.
 */
export function StatusView({ overview, onOpenIssue, onOpenPull }: Props) {
  const { rows, withoutPull } = statusRows(overview);
  const runs = useRuns(rows.flatMap((r) => r.pulls));
  const noSteps = [...runs.values()].some((s) => s.runs?.source === "checks");
  return (
    <section data-testid="status-view" aria-label="Status">
      {rows.length === 0 && <p className="muted">No open pull requests.</p>}
      <ul className="plain" data-testid="status-rows">
        {rows.map((row) => (
          <li key={row.key} className="status-row" data-testid={`status-row-${row.issue ? row.issue.issue.number : `pull-${row.pulls[0]?.number}`}`} data-mark={row.mark}>
            {row.issue ? (
              <div className="row">
                <span className="issue-main">
                  <button type="button" className="link" onClick={() => row.issue && onOpenIssue(row.issue.issue)}>
                    {issueKey(row.issue.issue)}
                  </button>{" "}
                  <span className="muted">{row.issue.title ?? ""}</span>
                </span>
                <span className={`badge ${row.issue.progress.state}`}>{STATE_LABEL[row.issue.progress.state]}</span>
              </div>
            ) : (
              <div className="row">
                <span className="issue-main">
                  <span className="muted">{row.pulls[0]?.repo}</span> {row.pulls[0]?.title}
                </span>
              </div>
            )}
            {row.pulls.map((p) => (
              <PullLine key={pullKey(p)} pull={p} state={runs.get(pullKey(p))} onOpen={() => onOpenPull(p.repo, p.number)} />
            ))}
          </li>
        ))}
      </ul>
      {noSteps && (
        <p className="muted" data-testid="status-no-steps">
          Steps are not readable: the GitHub App lacks Actions: read.
        </p>
      )}
      {withoutPull.length > 0 && (
        <details className="status-rest" data-testid="status-without-pull">
          <summary>
            {withoutPull.length} issue{withoutPull.length === 1 ? "" : "s"} with no pull request
          </summary>
          <ul className="plain">
            {withoutPull.map((i) => (
              <li key={issueKey(i.issue)} className="status-row" data-testid={`status-row-${i.issue.number}`}>
                <div className="row">
                  <span className="issue-main">
                    <button type="button" className="link" onClick={() => onOpenIssue(i.issue)}>
                      {issueKey(i.issue)}
                    </button>{" "}
                    <span className="muted">{i.title ?? ""}</span>
                  </span>
                  <span className={`badge ${i.progress.state}`}>{STATE_LABEL[i.progress.state]}</span>
                </div>
              </li>
            ))}
          </ul>
        </details>
      )}
    </section>
  );
}
