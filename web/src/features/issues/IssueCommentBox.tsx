import { useRef, useState } from "react";
import type { IssueRef } from "../../protocol.ts";
import { issueKey } from "../../shared/format.ts";
import { uuid } from "../../shared/uuid.ts";
import { issuesApi, refusalOf } from "./api.ts";

/**
 * Comment on an issue as yourself (issue #384, ADR 0092), folded until asked for. One id per
 * press, kept across a retry of that press, so a double click or a retry after a timeout posts
 * once. The thread itself stays on GitHub: the answer links to the comment there.
 */
export function IssueCommentBox({ issue }: { issue: IssueRef }) {
  const key = issueKey(issue);
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [said, setSaid] = useState<{ text: string; url?: string | undefined } | null>(null);
  const [error, setError] = useState<string | null>(null);
  // A new id once a comment went out; the same id while the person retries the same press.
  const id = useRef(uuid());

  const send = async () => {
    setBusy(true);
    setError(null);
    try {
      const r = await issuesApi.comment(issue, { request_id: id.current, body: text });
      setSaid(r.state === "posted" ? { text: "Posted on GitHub.", url: r.url ?? undefined } : { text: "GitHub did not answer: it may be there. Look on GitHub before posting it again." });
      id.current = uuid();
      setText("");
    } catch (e) {
      setError(refusalOf(e).text);
    } finally {
      setBusy(false);
    }
  };

  return (
    <details className="issue-comment" data-testid="issue-comment">
      <summary>Comment as yourself</summary>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (text.trim() && !busy) {
            void send();
          }
        }}
      >
        <label>
          <span className="sr-only">Comment on {key}</span>
          <textarea
            rows={4}
            value={text}
            placeholder="Markdown; posted on GitHub as you"
            onChange={(e) => {
              setText(e.target.value);
              setSaid(null);
            }}
          />
        </label>
        <span className="settings-actions">
          <button type="submit" disabled={busy || !text.trim()} data-testid="issue-comment-send">
            {busy ? "Posting…" : "Post comment"}
          </button>
        </span>
        {said && (
          <p className="muted" role="status" data-testid="issue-comment-said">
            {said.text}{" "}
            {said.url && (
              <a href={said.url} target="_blank" rel="noreferrer">
                See it<span aria-hidden="true"> ↗</span>
              </a>
            )}
          </p>
        )}
        {error && (
          <p className="warn" role="alert" data-testid="issue-comment-error">
            Not posted: {error}
          </p>
        )}
      </form>
    </details>
  );
}
