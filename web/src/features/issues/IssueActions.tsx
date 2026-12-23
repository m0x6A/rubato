import { type KeyboardEvent, useEffect, useRef, useState } from "react";
import type { ChangeOffer, IssueChange, IssueChangeResponse, IssueRef, StateAsk } from "../../protocol.ts";
import { issueKey } from "../../shared/format.ts";
import { Menu } from "../../shared/Menu.tsx";
import { WHY_NOT, issuesApi, refusalOf } from "./api.ts";

interface Props {
  issue: IssueRef;
  /** Closed on GitHub, as far as this page knows. */
  closed: boolean;
  /** Pinned somewhere in Rubato: *Remove* then has something to take away on a closed issue. */
  pinned: boolean;
  /** What the person may do, once the issue was read; before that every entry is offered and a
   * refusal says why. */
  offer?: ChangeOffer | undefined;
  /** The `updated_at` of the view acted on; a change of state does not depend on it. */
  baseUpdatedAt?: string | undefined;
  /** The button's words: "Issue" in an issue's header, "⋯" on a row. */
  button?: string;
  /** Whether *Remove* is offered: not on a row of issues that are pinned nowhere. */
  remove?: boolean;
  onChanged: (response: IssueChangeResponse, did: "close" | "reopen" | "remove") => void;
}

/** What each action answers with when it worked. */
const DONE = {
  close: "closed on GitHub",
  reopen: "reopened on GitHub",
  remove: "closed as not planned on GitHub and unpinned here",
};

/**
 * What a person does to an issue as themselves (issue #384, ADR 0092): close, reopen, remove. One
 * menu, never a second primary action. Close and reopen act at once, since either undoes the
 * other. *Remove* asks first, inline: it closes the issue as not planned and takes its pins out of
 * Rubato, and the pins do not come back by themselves.
 */
export function IssueActions({ issue, closed, pinned, offer, baseUpdatedAt, button = "Issue", remove = true, onChanged }: Props) {
  const key = issueKey(issue);
  const [busy, setBusy] = useState(false);
  const [asking, setAsking] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const keep = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (asking) {
      keep.current?.focus();
    }
  }, [asking]);

  const off = offer && !offer.can_state ? (WHY_NOT[offer.why_not ?? ""] ?? "You may not change this issue.") : null;

  const send = async (did: "close" | "reopen" | "remove", state: StateAsk) => {
    setBusy(true);
    setMessage(null);
    const change: IssueChange = { base_updated_at: baseUpdatedAt ?? new Date(0).toISOString(), state, leave_rubato: did === "remove" };
    try {
      const r = await issuesApi.change(issue, change);
      setMessage(r.still_pinned ? `${key} is closed on GitHub, but its pins could not be removed here. Choose Remove again.` : `${key}: ${DONE[did]}. The lists follow in a moment.`);
      onChanged(r, did);
    } catch (e) {
      setMessage(`${key} was not changed: ${refusalOf(e).text}`);
    } finally {
      setBusy(false);
    }
  };

  const entry = (close: () => void, label: string, detail: string, act: () => void, testId: string) => (
    <button
      type="button"
      role="menuitem"
      tabIndex={-1}
      data-testid={testId}
      aria-disabled={off !== null || busy || undefined}
      onClick={() => {
        if (off === null && !busy) {
          close();
          act();
        }
      }}
    >
      <span>{label}</span>
      <span className="muted">{detail}</span>
    </button>
  );

  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      setAsking(false);
    }
  };

  return (
    <span className="issue-actions" data-testid="issue-actions">
      <Menu button={button === "⋯" ? button : `${button} ▾`} buttonLabel={`Change ${key}…`} menuLabel={`Change ${key} on GitHub, as yourself`} buttonTestId="issue-actions-menu">
        {(close) => (
          <>
            {off && (
              <div className="pin-menu-heading" data-testid="issue-actions-off">
                {off}
              </div>
            )}
            {!closed && entry(close, "Close issue", "as done", () => void send("close", "completed"), "issue-close")}
            {closed && entry(close, "Reopen issue", "", () => void send("reopen", "open"), "issue-reopen")}
            {remove && (!closed || pinned) && entry(close, "Remove…", closed ? "unpin it here" : "close as not planned", () => setAsking(true), "issue-remove")}
            {!remove && !closed && entry(close, "Close as not planned", "", () => void send("close", "not_planned"), "issue-close-not-planned")}
          </>
        )}
      </Menu>
      {asking && (
        <div className="settings-delete issue-remove-ask" data-testid="issue-remove-confirm">
          <p className="warn">
            Remove {key}? It is closed on GitHub as not planned, and its pins and your queue entries for it go from Rubato. Reopen brings the issue back; it is pinned again by hand.
          </p>
          <span className="settings-actions" role="group" onKeyDown={onKeyDown}>
            <button
              type="button"
              data-testid="issue-remove-do"
              disabled={busy}
              onClick={() => {
                setAsking(false);
                void send("remove", "not_planned");
              }}
            >
              Remove #{issue.number}
            </button>
            <button ref={keep} type="button" onClick={() => setAsking(false)}>
              Keep it
            </button>
          </span>
        </div>
      )}
      {message && (
        <span className="issue-actions-result" role="status" data-testid="issue-actions-result">
          {message}
        </span>
      )}
    </span>
  );
}
