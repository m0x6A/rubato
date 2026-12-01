import { Suspense, lazy, useEffect, useRef, useState } from "react";
import type { IssueDetail, IssueLabel, IssueRef } from "../../protocol.ts";
import { issueKey, relative } from "../../shared/format.ts";
import { issuesApi, refusalOf } from "./api.ts";
import { IssueCommentBox } from "./IssueCommentBox.tsx";
import { IssueEdit } from "./IssueEdit.tsx";

const Markdown = lazy(() => import("../../shared/Markdown.tsx"));

/** What `refreshKey` would say for an issue as GitHub showed it. */
const seenKey = (d: IssueDetail) => `${d.state}:${d.title}`;

/** A label as GitHub names it; its colour, when GitHub gave one, as a dot beside the name. */
export function Label({ label }: { label: IssueLabel }) {
  return (
    <span className="badge issue-label">
      {label.color && <span className="label-dot" aria-hidden="true" style={{ background: `#${label.color}` }} />}
      {label.name}
    </span>
  );
}

/**
 * An issue's description (issue #384, ADR 0092): read from GitHub when this part is first shown
 * and again when `refreshKey` changes, never before, so opening an issue costs no read. The
 * description is rendered as Markdown under the rules of plan text (ADR 0079): its HTML shows as
 * text. Comments stay on GitHub, behind the link.
 */
export function IssueDescription({
  issue,
  active,
  refreshKey,
  fresh,
  onRead,
  onNotice,
}: {
  issue: IssueRef;
  active: boolean;
  refreshKey?: string | undefined;
  /** The issue as an action just left it: shown without another read. */
  fresh?: IssueDetail | null | undefined;
  /** Each time GitHub was read: the menu learns what the person may do. */
  onRead?: ((detail: IssueDetail) => void) | undefined;
  /** Says what a save did. */
  onNotice?: ((text: string) => void) | undefined;
}) {
  const [editing, setEditing] = useState(false);
  const [detail, setDetail] = useState<IssueDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [nonce, setNonce] = useState(0);
  // Once shown, it keeps reading on a change: the part stays mounted while another shows.
  const [opened, setOpened] = useState(active);
  useEffect(() => {
    if (active) {
      setOpened(true);
    }
  }, [active]);
  const key = issueKey(issue);
  // The read of this issue (and Try again) that is running or last answered, and the
  // `refreshKey` of what it showed. A `refreshKey` that only caught up with what was read (the
  // overview learning the title after the first read) reads nothing more.
  const read = useRef<{ id: string; running: boolean; seen: string | null } | null>(null);
  const latest = useRef(refreshKey);
  latest.current = refreshKey;
  const [again, setAgain] = useState(0);

  useEffect(() => {
    if (!opened) {
      return;
    }
    const id = `${key}|${nonce}|${again}`;
    const last = read.current;
    if (last?.id === id && (last.running || last.seen === refreshKey)) {
      return;
    }
    const asked = refreshKey;
    read.current = { id, running: true, seen: null };
    setError(null);
    issuesApi.view(issue).then(
      (d) => {
        if (read.current?.id !== id) {
          return;
        }
        read.current = { id, running: false, seen: seenKey(d) };
        setDetail(d);
        onRead?.(d);
        // GitHub's side changed while this read ran, and not to what it showed: once more.
        if (latest.current !== asked && latest.current !== seenKey(d)) {
          setAgain((n) => n + 1);
        }
      },
      (e: unknown) => {
        if (read.current?.id !== id) {
          return;
        }
        read.current = { id, running: false, seen: null };
        setError(refusalOf(e).text);
      },
    );
    // `key` stands for the issue.
  }, [key, opened, refreshKey, nonce, again]);

  useEffect(() => {
    if (fresh) {
      setDetail(fresh);
      setError(null);
      if (read.current) {
        read.current = { ...read.current, running: false, seen: seenKey(fresh) };
      }
    }
  }, [fresh]);

  if (error && !detail) {
    return (
      <div data-testid="issue-description">
        <p className="warn" role="alert">
          Could not read {key}: {error}
        </p>
        <button type="button" onClick={() => setNonce((n) => n + 1)}>
          Try again
        </button>
      </div>
    );
  }
  if (!detail) {
    return (
      <div data-testid="issue-description" aria-busy="true">
        <p className="muted">Reading {key} from GitHub…</p>
      </div>
    );
  }
  const d = detail;
  if (editing) {
    return (
      <div data-testid="issue-description">
        <IssueEdit
          detail={d}
          onCancel={() => setEditing(false)}
          onSaved={(saved) => {
            setDetail(saved);
            onRead?.(saved);
            setEditing(false);
            onNotice?.(`${key} saved on GitHub.`);
          }}
          onLookAgain={() =>
            issuesApi.view(issue).then(
              (now) => now,
              () => null,
            )
          }
        />
      </div>
    );
  }
  const mayEdit = d.offer.can_text || d.offer.can_labels;
  return (
    <div data-testid="issue-description">
      <p className="muted issue-facts">
        <span className={d.state === "open" ? "badge in" : "badge ended"} data-testid="issue-github-state">
          {d.state === "open" ? "open" : d.state_reason === "not_planned" ? "closed · not planned" : "closed"}
        </span>{" "}
        {d.author && <>{d.author} · </>}changed {relative(d.updated_at)} ·{" "}
        <a href={d.url} target="_blank" rel="noreferrer">
          comments on GitHub<span aria-hidden="true"> ↗</span>
        </a>{" "}
        {mayEdit && (
          <button type="button" className="link" data-testid="issue-edit-open" onClick={() => setEditing(true)}>
            Edit…
          </button>
        )}
      </p>
      {(d.labels ?? []).length > 0 && (
        <p className="labels" data-testid="issue-labels">
          {(d.labels ?? []).map((l) => (
            <Label key={l.name} label={l} />
          ))}
        </p>
      )}
      {d.body?.trim() ? (
        <div className="pull-body" data-testid="issue-body">
          {/* As written while the renderer loads. */}
          <Suspense fallback={<p style={{ whiteSpace: "pre-wrap" }}>{d.body}</p>}>
            <Markdown text={d.body} />
          </Suspense>
        </div>
      ) : (
        <p className="muted" data-testid="issue-no-body">
          No description.
        </p>
      )}
      {d.offer.can_comment && <IssueCommentBox issue={issue} />}
    </div>
  );
}
