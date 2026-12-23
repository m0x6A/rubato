import type { IssueRef, OpenPull, Overview } from "../../protocol.ts";
import { STATE_LABEL, issueKey, relative } from "../../shared/format.ts";
import { IssueLink } from "../../shared/IssueLink.tsx";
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

/** The cells of one pull request: what it is, how its checks stand, where its workflow is, how old that reading is. */
function PullCells({ pull, state, onOpen }: { pull: OpenPull; state: RunsState | undefined; onOpen: () => void }) {
  const mark = MARK[pull.checks === "none" ? "waiting" : markOf(pull)];
  const line = runLine(pull, state?.runs ?? null);
  const read = state?.runs && state.runs.head_sha === pull.head_sha ? state.runs.read_at : null;
  const showAge = read !== null && (line.running || Date.now() - Date.parse(read) > OLD_MS);
  return (
    <>
      <td className="status-pr">
        <button type="button" className="link" onClick={onOpen}>
          PR #{pull.number}
        </button>{" "}
        <span className="muted">{pull.title}</span>
        {pull.draft && (
          <>
            {" "}
            <span className="badge draft-badge">draft</span>
          </>
        )}
      </td>
      <td>
        <span className={mark.cls}>{pull.checks === "none" ? "no checks" : mark.word}</span>
      </td>
      <td className="status-run">
        {/* The badge already says what the folded checks say: words only when the runs add some. */}
        {line.plain ? null : line.href && /^https?:\/\//.test(line.href) ? (
          <a href={line.href} target="_blank" rel="noreferrer" title="Opens the job on GitHub">
            {line.text} ↗
          </a>
        ) : (
          <span>{line.text}</span>
        )}
        {line.moreFailed > 0 && <span className="muted"> · +{line.moreFailed} more failed</span>}
        {state?.failed && <span className="muted">{line.plain ? "" : " · "}could not read runs</span>}
      </td>
      <td className="status-read muted">{showAge && read ? relative(read) : ""}</td>
    </>
  );
}

/**
 * The Status page (issues #373, #378): what is failing, and where each piece of work is right
 * now. A table with one group of rows per open issue, a row per pull request of it with the
 * workflow step it is on; failed first. Nothing to do here but look and go: the issue and the
 * pull request open in Rubato, the job on GitHub.
 */
export function StatusView({ overview, onOpenIssue, onOpenPull }: Props) {
  const { rows, withoutPull } = statusRows(overview);
  const runs = useRuns(rows.flatMap((r) => r.pulls));
  const noSteps = [...runs.values()].some((s) => s.runs?.source === "checks");
  return (
    <section data-testid="status-view" aria-label="Status">
      <h2>Status</h2>
      <p className="muted page-purpose">Open pull requests and where their checks are, failed first.</p>
      {rows.length === 0 ? (
        <p className="muted">No open pull requests.</p>
      ) : (
        <div className="status-scroll">
          <table className="status-table" data-testid="status-rows">
            <thead>
              <tr>
                <th scope="col">Issue</th>
                <th scope="col">Pull request</th>
                <th scope="col">Checks</th>
                <th scope="col">Workflow, job and step</th>
                <th scope="col">Read</th>
              </tr>
            </thead>
            {rows.map((row) => (
              <tbody key={row.key} className="status-group" data-testid={`status-row-${row.issue ? row.issue.issue.number : `pull-${row.pulls[0]?.number}`}`} data-mark={row.mark}>
                {row.pulls.map((p, n) => (
                  <tr key={pullKey(p)} data-testid={`status-pull-${p.number}`}>
                    {n === 0 && (
                      <th scope="rowgroup" rowSpan={row.pulls.length} className="status-issue">
                        {row.issue ? (
                          <>
                            <IssueLink issue={row.issue.issue} title={row.issue.title} onOpen={() => row.issue && onOpenIssue(row.issue.issue)} />
                            <span className="issue-meta">
                              {row.issue.title && <span aria-hidden="true">{issueKey(row.issue.issue)}</span>}
                              <span className={`state-word ${row.issue.progress.state}`}>{STATE_LABEL[row.issue.progress.state]}</span>
                            </span>
                          </>
                        ) : (
                          <span className="muted">{p.repo} · no tracked issue</span>
                        )}
                      </th>
                    )}
                    <PullCells pull={p} state={runs.get(pullKey(p))} onOpen={() => onOpenPull(p.repo, p.number)} />
                  </tr>
                ))}
              </tbody>
            ))}
          </table>
        </div>
      )}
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
                    <IssueLink issue={i.issue} title={i.title} onOpen={() => onOpenIssue(i.issue)} />
                    <span className="issue-meta">
                      {i.title && <span aria-hidden="true">{issueKey(i.issue)}</span>}
                      <span className={`state-word ${i.progress.state}`}>{STATE_LABEL[i.progress.state]}</span>
                    </span>
                  </span>
                </div>
              </li>
            ))}
          </ul>
        </details>
      )}
    </section>
  );
}
