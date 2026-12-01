import { useState } from "react";
import type { IssueChange, IssueDetail } from "../../protocol.ts";
import { issueKey } from "../../shared/format.ts";
import { issuesApi, refusalOf } from "./api.ts";

interface Props {
  detail: IssueDetail;
  /** The issue as GitHub left it after the save. */
  onSaved: (detail: IssueDetail) => void;
  onCancel: () => void;
  /** Read the issue again, after someone else changed it; resolves to what GitHub now holds. */
  onLookAgain: () => Promise<IssueDetail | null>;
}

const same = (a: string[], b: string[]) => a.length === b.length && [...a].sort().join("\n") === [...b].sort().join("\n");

/**
 * Edit an issue's title, description and labels as yourself (issue #384, ADR 0092). Only what
 * changed is sent, with the `updated_at` the person saw: if the issue changed meanwhile the save
 * is refused, their text stays in the form, and they look again before saving over it. What the
 * person may not change (the text without push or authorship, labels without triage) is off.
 */
export function IssueEdit({ detail, onSaved, onCancel, onLookAgain }: Props) {
  const key = issueKey(detail.issue);
  const before = (detail.labels ?? []).map((l) => l.name);
  const [base, setBase] = useState(detail);
  const [title, setTitle] = useState(detail.title);
  const [body, setBody] = useState(detail.body ?? "");
  const [labels, setLabels] = useState<string[]>(before);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [changed, setChanged] = useState(false);
  const offer = detail.offer;

  const change: IssueChange = { base_updated_at: base.updated_at, leave_rubato: false };
  if (title !== base.title) {
    change.title = title;
  }
  if (body !== (base.body ?? "")) {
    change.body = body;
  }
  if (
    !same(
      labels,
      (base.labels ?? []).map((l) => l.name),
    )
  ) {
    change.labels = labels;
  }
  const nothing = change.title === undefined && change.body === undefined && change.labels === undefined;

  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      const r = await issuesApi.change(detail.issue, change);
      onSaved(r.detail);
    } catch (e) {
      const refusal = refusalOf(e);
      setChanged(refusal.reason === "changed_since");
      setError(refusal.text);
    } finally {
      setBusy(false);
    }
  };

  const lookAgain = async () => {
    setBusy(true);
    const now = await onLookAgain();
    setBusy(false);
    if (now) {
      // Their text stays; the next save starts from what GitHub now holds.
      setBase(now);
      setChanged(false);
      setError(null);
    }
  };

  return (
    <form
      className="issue-edit"
      data-testid="issue-edit"
      aria-label={`Edit ${key}`}
      onSubmit={(e) => {
        e.preventDefault();
        if (!nothing && !busy) {
          void save();
        }
      }}
    >
      <label>
        Title
        <input type="text" value={title} maxLength={256} required disabled={!offer.can_text} onChange={(e) => setTitle(e.target.value)} />
      </label>
      <label>
        Description <span className="muted">Markdown</span>
        <textarea rows={12} value={body} disabled={!offer.can_text} onChange={(e) => setBody(e.target.value)} />
      </label>
      {!offer.can_text && (
        <p className="muted" data-testid="issue-edit-text-off">
          The text is changed by its author or by someone with push access to the repo.
        </p>
      )}
      {(detail.repo_labels ?? []).length > 0 && (
        <fieldset disabled={!offer.can_labels}>
          <legend>Labels</legend>
          <div className="labels">
            {(detail.repo_labels ?? []).map((l) => (
              <label key={l.name} className="check">
                <input type="checkbox" checked={labels.includes(l.name)} onChange={(e) => setLabels((now) => (e.target.checked ? [...now, l.name] : now.filter((n) => n !== l.name)))} /> {l.name}
              </label>
            ))}
          </div>
          {!offer.can_labels && <p className="muted">Labels are set by someone with triage or push access to the repo.</p>}
        </fieldset>
      )}
      {base !== detail && (
        <details open data-testid="issue-edit-theirs">
          <summary>What is on GitHub now; saving replaces it with yours</summary>
          <p>
            <strong>{base.title}</strong>
          </p>
          <p style={{ whiteSpace: "pre-wrap" }}>{base.body}</p>
        </details>
      )}
      {error && (
        <p className="warn" role="alert" data-testid="issue-edit-error">
          {key} was not saved: {error}{" "}
          {changed && (
            <button type="button" disabled={busy} onClick={() => void lookAgain()}>
              Look again
            </button>
          )}
        </p>
      )}
      <span className="settings-actions">
        <button type="submit" className="primary" disabled={busy || nothing} data-testid="issue-edit-save">
          {busy ? "Saving…" : "Save"}
        </button>
        <button type="button" onClick={onCancel} disabled={busy}>
          Cancel
        </button>
      </span>
    </form>
  );
}
