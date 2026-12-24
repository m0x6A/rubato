import { useState } from "react";
import type { IssueRef, Overview, Topic } from "../../protocol.ts";
import { Confirm } from "../../shared/Confirm.tsx";
import { isFinished } from "../../shared/finished.ts";
import { STATE_LABEL, issueKey, relative } from "../../shared/format.ts";
import { IssueLink } from "../../shared/IssueLink.tsx";
import { uuid } from "../../shared/uuid.ts";
import { same, useTopics } from "./context.ts";
import { Box } from "./TopicCard.tsx";
import { useAct } from "./useAct.ts";

export const goalsOf = (topics: Topic[] | undefined, issue?: IssueRef): Topic[] => (topics ?? []).filter((t) => t.kind === "goal" && t.state === "open" && (!issue || (t.issues ?? []).some((i) => issueKey(i) === issueKey(issue))));

/** One goal: why it is worth it, how far its issues are, and the issues themselves. */
function Goal({ goal, overview, onOpen, open }: { goal: Topic; overview: Overview; onOpen: (i: IssueRef) => void; open: boolean }) {
  const { me, act } = useTopics();
  const { busy, failed, run } = useAct();
  const refs = goal.issues ?? [];
  const issues = refs.map((r) => ({ ref: r, issue: overview.issues.find((i) => issueKey(i.issue) === issueKey(r)) }));
  const done = issues.filter((i) => i.issue && isFinished(i.issue)).length;
  const free = overview.issues.filter((i) => !isFinished(i) && !refs.some((r) => issueKey(r) === issueKey(i.issue)));
  const [saying, setSaying] = useState(false);
  const said = goal.replies ?? [];
  const set = (next: IssueRef[]) => void run(() => act(goal.id, { act: "set_issues", issues: next }));
  return (
    <li>
      <details className="goal" open={open} data-testid={`goal-${goal.id}`}>
        <summary>
          <strong>{goal.text}</strong> <span className="muted">{refs.length === 0 ? "no issues yet" : `${done} of ${refs.length} done`}</span>
        </summary>
        {goal.why && <p className="topic-why">{goal.why}</p>}
        <ul className="plain">
          {issues.map(({ ref, issue }) => (
            <li key={issueKey(ref)} className="goal-issue">
              <span className="issue-main">
                {issue ? <IssueLink issue={ref} title={issue.title} onOpen={() => onOpen(ref)} /> : <a href={`https://github.com/${ref.repo}/issues/${ref.number}`}>{issueKey(ref)}</a>}
                {issue && <span className={`state-word ${issue.progress.state}`}> {STATE_LABEL[issue.progress.state]}</span>}
              </span>
              {me && (
                <button type="button" className="link" disabled={busy} aria-label={`Take ${issueKey(ref)} out of the goal`} onClick={() => set(refs.filter((r) => r !== ref))}>
                  take out
                </button>
              )}
            </li>
          ))}
        </ul>
        {said.length > 0 && (
          <ol className="plain topic-replies" aria-label={`Said about ${goal.text}`}>
            {said.map((r) => (
              <li key={r.id}>
                <strong>{r.author}</strong> <span className="muted">{relative(r.at)}</span>
                <div className="topic-text">{r.text}</div>
              </li>
            ))}
          </ol>
        )}
        {saying && (
          <Box
            label="About this goal"
            send="Say it"
            busy={busy}
            onCancel={() => setSaying(false)}
            onSend={(text) =>
              run(async () => {
                await act(goal.id, { act: "reply", id: uuid(), text });
                setSaying(false);
              })
            }
          />
        )}
        {me && (
          <div className="topic-acts">
            {free.length > 0 && (
              <select aria-label={`Add an issue to ${goal.text}`} value="" disabled={busy} onChange={(e) => set([...refs, ...free.filter((i) => issueKey(i.issue) === e.target.value).map((i) => i.issue)])}>
                <option value="">Add an issue…</option>
                {free.map((i) => (
                  <option key={issueKey(i.issue)} value={issueKey(i.issue)}>
                    {i.title ? `${i.title} (${issueKey(i.issue)})` : issueKey(i.issue)}
                  </option>
                ))}
              </select>
            )}
            <Confirm ask="Reached…" confirm="Yes, reached" keep="Not yet" explain={<p className="muted">It closes for the whole team, and agents stop reading it.</p>} disabled={busy} onConfirm={() => void run(() => act(goal.id, { act: "done" }))} />
            {!saying && (
              <button type="button" className="link" disabled={busy} onClick={() => setSaying(true)}>
                Talk about it…
              </button>
            )}
            {same(goal.asked_by, me.login) && (
              <Confirm ask="Drop…" confirm="Drop the goal" keep="Keep it" explain={<p className="muted">It goes for the whole team, with what was said about it. The issues stay.</p>} disabled={busy} onConfirm={() => void run(() => act(goal.id, { act: "withdraw" }))} />
            )}
          </div>
        )}
        {failed && (
          <p className="warn" role="alert">
            {failed}
          </p>
        )}
      </details>
    </li>
  );
}

/** The goals of the workspace (ADR 0093): why groups of issues exist, and how far each has come. */
export function Goals({ overview, onOpen }: { overview: Overview; onOpen: (i: IssueRef) => void }) {
  const { view, me, raise } = useTopics();
  const { busy, failed, run } = useAct();
  const [adding, setAdding] = useState(false);
  const goals = goalsOf(view?.topics);
  const reached = (view?.topics ?? []).filter((t) => t.kind === "goal" && t.state === "settled");
  return (
    <div data-testid="goals">
      {goals.length === 0 && !adding && <p className="muted">No goals yet. A goal says why a group of issues exists; every agent that works on one of them reads it.</p>}
      <ul className="plain goals">
        {goals.map((g, i) => (
          <Goal key={g.id} goal={g} overview={overview} onOpen={onOpen} open={i === 0} />
        ))}
      </ul>
      {reached.length > 0 && (
        <details className="fold" data-testid="goals-reached">
          <summary>Reached ({reached.length})</summary>
          <ul className="plain">
            {reached.map((g) => (
              <li key={g.id}>
                {g.text}{" "}
                <span className="muted">
                  · {g.outcome?.by}, {relative(g.outcome?.at ?? g.at)}
                </span>
              </li>
            ))}
          </ul>
        </details>
      )}
      {me && !adding && (
        <button type="button" className={goals.length === 0 ? "primary" : undefined} data-testid="new-goal" onClick={() => setAdding(true)}>
          New goal…
        </button>
      )}
      {adding && (
        <Box
          label="The goal, and under it why it is worth it"
          send="Add goal"
          busy={busy}
          onCancel={() => setAdding(false)}
          onSend={(text) =>
            run(async () => {
              const [first = "", ...rest] = text.trim().split("\n");
              const why = rest.join("\n").trim();
              await raise({ kind: "goal", text: first, ...(why ? { why } : {}) });
              setAdding(false);
            })
          }
        />
      )}
      {failed && (
        <p className="warn" role="alert">
          {failed}
        </p>
      )}
    </div>
  );
}

/** The goals an issue belongs to, on the issue: one line, absent without any. */
export function GoalLine({ issue, onOpenGoals }: { issue: IssueRef; onOpenGoals: () => void }) {
  const goals = goalsOf(useTopics().view?.topics, issue);
  if (goals.length === 0) {
    return null;
  }
  return (
    <p className="goal-line" data-testid="goal-line">
      <span className="muted">Part of</span>{" "}
      {goals.map((g, i) => (
        <span key={g.id}>
          {i > 0 && ", "}
          <button type="button" className="link" title={g.why ?? undefined} onClick={onOpenGoals}>
            {g.text}
          </button>
        </span>
      ))}
    </p>
  );
}
