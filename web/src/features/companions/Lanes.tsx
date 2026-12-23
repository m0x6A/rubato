import { type DragEvent, useState } from "react";
import { Confirm } from "../../shared/Confirm.tsx";
import type { AgentLine, IssueRef, IssueSummary, Me, Overview, PairingInfo, QueuedIssue, SessionState, SessionStatus } from "../../protocol.ts";
import { getIssueDrag, hasIssueDrag } from "../../shared/dnd.ts";
import { issueKey, relative } from "../../shared/format.ts";
import { IssueLink } from "../../shared/IssueLink.tsx";
import { Menu } from "../../shared/Menu.tsx";
import { AgentLineView, agentLineFor } from "./AgentLine.tsx";

/**
 * A working session whose last signal is older than this is shown as unknown, never as working
 * (the trust check). The server's default for `session_stale_secs`.
 */
export const SESSION_STALE_SECS = 120;

/**
 * The companion stale threshold N when the overview does not carry one (an older server): the
 * AGENTS.md default of 10 minutes. The server's own N is `Overview.companion_silent_secs` (#105).
 */
export const DEFAULT_COMPANION_SILENT_SECS = 600;

/** How fresh a companion's signal is: 1 just now, 0 at the stale threshold or never seen. */
export function freshness(lastSeen: string | null | undefined, now = Date.now(), staleMs = DEFAULT_COMPANION_SILENT_SECS * 1000): number {
  if (!lastSeen) {
    return 0;
  }
  return Math.max(0, Math.min(1, 1 - (now - Date.parse(lastSeen)) / staleMs));
}

/** What to show for a session: its status, or unknown when the signal stopped flowing. */
export function shownStatus(s: SessionState, now = Date.now(), staleSecs = SESSION_STALE_SECS): SessionStatus {
  return s.status === "working" && now - Date.parse(s.last_seen) > staleSecs * 1000 ? "unknown" : s.status;
}

/** Lanes in the order they are shown: your own first, then by user and host; revoked last. */
export function orderLanes(companions: PairingInfo[], me: Me | null): PairingInfo[] {
  const rank = (c: PairingInfo) => (c.revoked_at ? 2 : me && c.user === me.login ? 0 : 1);
  return [...companions].sort((a, b) => rank(a) - rank(b) || a.user.localeCompare(b.user) || a.hostname.localeCompare(b.hostname));
}

const sameIssue = (a: IssueRef, b: IssueRef) => a.repo === b.repo && a.number === b.number;

/** A queued entry being dragged within its lane, to reorder it. */
const ENTRY_MIME = "application/x-rubato-queue-entry";

export interface LaneActions {
  /** Queue an issue on one of the caller's lanes. */
  onQueue: (issue: IssueRef, companionId: string) => void;
  /** The lane's full new order. */
  onReorder: (companionId: string, issues: IssueRef[]) => void;
  onUnqueue: (issue: IssueRef, companionId: string) => void;
  /** Launch on that lane's companion. Only the issue and the companion are sent; the server resolves the caps. */
  onStart: (issue: IssueRef, companionId: string) => void;
  onRevoke: (companionId: string) => void;
  /** Open the issue a session or a queued entry is for. */
  onOpenIssue?: ((issue: IssueRef) => void) | undefined;
}

interface LaneProps extends LaneActions {
  companion: PairingInfo;
  own: boolean;
  sessions: SessionState[];
  /** What launched agents last said (ADR 0071). */
  agentLines: AgentLine[];
  queue: QueuedIssue[];
  issues: IssueSummary[];
  titles: Map<string, string>;
  /** The server's companion stale threshold N, in milliseconds: the bar is empty past it. */
  staleMs: number;
  /** Each session's part in a fleet (ADR 0072), by launch id: `lead`, or the lead it works for. */
  fleet: Map<string, FleetPart>;
}

/** A launch's part in a person's fleet: their lead agent, or a worker it started. */
export type FleetPart = { kind: "lead" } | { kind: "worker"; lead: string };

/** The fleet parts of the overview's leads (ADR 0072): empty while the orchestrator flag is off. */
export function fleetParts(overview: Overview): Map<string, FleetPart> {
  const out = new Map<string, FleetPart>();
  for (const l of overview.leads ?? []) {
    out.set(l.launch_id, { kind: "lead" });
    for (const w of l.workers) {
      out.set(w, { kind: "worker", lead: l.launch_id });
    }
  }
  return out;
}

/** How a companion's Claude Code is billed, when not the developer's own login (ADR 0076). */
export const AUTH_LABEL: Record<string, string> = { api_key: "API key", bedrock: "Bedrock", vertex: "Vertex" };

function Lane({ companion: c, own, sessions, agentLines, queue, issues, titles, staleMs, fleet, onQueue, onReorder, onUnqueue, onStart, onRevoke, onOpenIssue }: LaneProps) {
  // "yes": an issue is over this lane and it will take it; "no": it is not the caller's lane.
  const [over, setOver] = useState<"yes" | "no" | null>(null);
  const takes = own && !c.revoked_at;
  const order = queue.map((q) => q.issue);
  const [more, setMore] = useState(false);
  const billed = c.claude_auth ? AUTH_LABEL[c.claude_auth] : undefined;
  const hasMore = takes || c.client === "headless" || billed !== undefined;

  const dragOver = (e: DragEvent<HTMLElement>) => {
    if (!hasIssueDrag(e)) {
      return;
    }
    if (takes) {
      e.preventDefault();
      e.dataTransfer.dropEffect = "copy";
      setOver("yes");
    } else {
      // No preventDefault: the browser shows the lane takes no drop, and none is delivered.
      e.dataTransfer.dropEffect = "none";
      setOver("no");
    }
  };
  const drop = (e: DragEvent<HTMLElement>) => {
    setOver(null);
    const issue = getIssueDrag(e);
    if (!takes || !issue) {
      return;
    }
    e.preventDefault();
    onQueue(issue, c.companion_id);
  };
  const move = (from: number, to: number) => {
    if (to < 0 || to >= order.length || from === to) {
      return;
    }
    const next = [...order];
    const [it] = next.splice(from, 1);
    next.splice(to, 0, it as IssueRef);
    onReorder(c.companion_id, next);
  };
  // An issue Rubato tracks here can be opened; another (queued, not pinned) is only named.
  const titleOf = (ref: IssueRef) => issues.find((x) => sameIssue(x.issue, ref))?.title ?? titles.get(issueKey(ref));
  /** The key for the quiet line; nothing when the key already stands in for a title nobody knows. */
  const keyOnce = (ref: IssueRef) => (titleOf(ref) ? `${issueKey(ref)} · ` : "");
  const nameOf = (ref: IssueRef) => {
    const tracked = issues.find((x) => sameIssue(x.issue, ref));
    const title = titleOf(ref);
    return tracked && onOpenIssue ? <IssueLink issue={ref} title={title} onOpen={() => onOpenIssue(ref)} /> : <strong className="issue-link">{title ?? issueKey(ref)}</strong>;
  };
  const state = c.revoked_at ? "revoked" : c.connected ? "connected" : c.last_seen ? `last seen ${relative(c.last_seen)}` : "never connected";
  const share = freshness(c.last_seen, Date.now(), staleMs);

  return (
    <li
      className={["lane", own ? "own" : "", over === "yes" ? "drop-over" : "", over === "no" ? "drop-refused" : ""].filter(Boolean).join(" ")}
      data-testid={`lane-${c.companion_id}`}
      aria-label={`${own ? "Your companion" : `${c.user}'s companion`} ${c.hostname}`}
      onDragEnter={dragOver}
      onDragOver={dragOver}
      onDragLeave={(e) => {
        if (!(e.relatedTarget instanceof Node) || !e.currentTarget.contains(e.relatedTarget)) {
          setOver(null);
        }
      }}
      onDrop={drop}
    >
      <header data-testid={`companion-${c.user}`}>
        <span>
          <i className={c.connected && !c.revoked_at ? "led live" : "led"} aria-hidden="true" /> <strong>{c.hostname}</strong> <span className="muted">{own ? "yours" : c.user}</span>
          <div className={c.connected && !c.revoked_at ? "muted" : "warn"}>{state}</div>
          {/* Connected says it all; the bar is for one that is not, draining towards the alert (#105). */}
          {!c.revoked_at && !c.connected && (
            <span className="fresh" data-testid={`fresh-${c.companion_id}`} data-share={share.toFixed(2)} aria-hidden="true">
              <b className={share > 0 ? "fading" : "stale"} style={{ width: `${Math.round(share * 100)}%` }} />
            </span>
          )}
        </span>
        {hasMore && (
          <button type="button" aria-expanded={more} aria-controls={`about-${c.companion_id}`} aria-label={`Details of ${c.hostname}`} onClick={() => setMore((m) => !m)}>
            Details
          </button>
        )}
      </header>
      {/* What kind of machine it is, how it is billed, and the rare way to end it: on request (issue #390). */}
      {hasMore && more && (
        <div id={`about-${c.companion_id}`} className="lane-about" data-testid={`about-${c.companion_id}`}>
          {c.client === "headless" && <p>Headless: an agent-only client owned by {c.user}. It has no terminal; each turn is a claude -p child.</p>}
          {billed && <p data-testid={`auth-${c.companion_id}`}>Claude Code here is billed through {billed}: spend is real money per token.</p>}
          {/* Revoking cannot be taken back from here: the machine has to be paired again. Asked once. */}
          {takes && (
            <Confirm
              ask="Revoke…"
              askLabel={`Revoke ${c.hostname}`}
              confirm={`Revoke ${c.hostname}`}
              confirmTestId={`confirm-revoke-${c.companion_id}`}
              keep="Keep it"
              onConfirm={() => onRevoke(c.companion_id)}
              explain={<span className="warn">It starts no more sessions for you until it is paired again.</span>}
              wrap={(question) => <span className="settings-delete">{question}</span>}
            />
          )}
        </div>
      )}
      {over === "no" && <p className="warn" role="status">{c.revoked_at ? "This companion is revoked: it takes no issues." : `This is ${c.user}'s companion: you can queue issues only on your own.`}</p>}
      {over === "yes" && <p className="drop-hint">Drop to queue here</p>}

      {sessions.length === 0 ? null : (
        <ul className="plain" aria-label={`Sessions on ${c.hostname}`}>
          {sessions.map((s, i) => {
            const status = shownStatus(s);
            const part = s.launch_id ? fleet.get(s.launch_id) : undefined;
            const line = agentLineFor(agentLines, s);
            return (
              <li key={s.session_id ?? i} className="lane-row" data-testid="lane-session">
                <span>
                  {s.issue ? nameOf(s.issue) : <span className="warn">no issue{s.branch ? ` (branch ${s.branch})` : ""}</span>}
                  {part?.kind === "lead" && (
                    <span className="badge" data-testid="fleet-lead" title={`${c.user}'s lead agent: it starts, messages and stops only the workers it launched for ${c.user}`}>
                      lead
                    </span>
                  )}
                  {part?.kind === "worker" && (
                    <span className="badge" data-testid="fleet-worker" title={`Started by ${c.user}'s lead agent (launch ${part.lead.slice(0, 8)})`}>
                      via lead
                    </span>
                  )}
                  <div className="muted">
                    {s.issue ? keyOnce(s.issue) : ""}seen {relative(s.last_seen)}
                    {s.spend_usd !== undefined && s.spend_usd !== null ? ` · $${s.spend_usd.toFixed(2)}` : ""}
                  </div>
                  {line && <AgentLineView line={line} session={s} />}
                </span>
                <span className={`badge ${status}`} data-led={status === "working" ? "breathe" : undefined} title={status === "unknown" && s.status === "working" ? "It reported working, but no signal has arrived for a while" : undefined}>
                  {status}
                </span>
              </li>
            );
          })}
        </ul>
      )}

      {queue.length > 0 && <h4>Queue ({queue.length})</h4>}
      {queue.length === 0 ? (
        // An empty lane says one thing, and only where something can be done about it.
        takes ? (
          <p className="muted lane-empty" data-testid="lane-empty">
            {sessions.length === 0 ? "Idle. " : ""}Drag an issue here to queue it.
          </p>
        ) : sessions.length === 0 ? (
          <p className="muted lane-empty" data-testid="lane-empty">
            Idle.
          </p>
        ) : null
      ) : (
        <ol className="plain" aria-label={`Queue on ${c.hostname}`}>
          {queue.map((q, i) => {
            const key = issueKey(q.issue);
            const tracked = issues.find((x) => sameIssue(x.issue, q.issue));
            const pinned = (tracked?.pins.length ?? 0) > 0;
            // Finished on GitHub (#265): it will not start; the row stays so its owner can remove it.
            const why = tracked?.finished ? "finished on GitHub" : !pinned ? "pin first" : !c.connected ? "companion not connected" : null;
            return (
              <li
                key={key}
                className="lane-row queue-entry"
                data-testid={`queued-${q.issue.number}`}
                draggable={takes}
                onDragStart={(e) => {
                  e.dataTransfer.setData(ENTRY_MIME, String(i));
                  e.dataTransfer.effectAllowed = "move";
                }}
                onDragOver={(e) => {
                  if (takes && Array.from(e.dataTransfer.types).includes(ENTRY_MIME)) {
                    e.preventDefault();
                    e.dataTransfer.dropEffect = "move";
                  }
                }}
                onDrop={(e) => {
                  const from = e.dataTransfer.getData(ENTRY_MIME);
                  if (takes && from !== "") {
                    e.preventDefault();
                    e.stopPropagation();
                    move(Number(from), i);
                  }
                }}
              >
                <span>
                  {nameOf(q.issue)}
                  <div className="muted">
                    {keyOnce(q.issue)}queued by {q.queued_by} {relative(q.queued_at)}
                    {why ? ` · ${why}` : ""}
                  </div>
                  {q.last_start_error && <div className="warn">did not start: {q.last_start_error}</div>}
                </span>
                {takes && (
                  <span className="row-end">
                    {/* Order and removal are rare, and dragging does the first too: behind one menu. */}
                    <Menu button="⋯" buttonLabel={`Change ${key} in the queue`} menuLabel={`${key} in the queue`}>
                      {(close) => (
                        <>
                          {entry(close, `Move ${key} up`, "Move up", i === 0, () => move(i, i - 1))}
                          {entry(close, `Move ${key} down`, "Move down", i === queue.length - 1, () => move(i, i + 1))}
                          {entry(close, `Remove ${key} from the queue`, "Remove", false, () => onUnqueue(q.issue, c.companion_id))}
                        </>
                      )}
                    </Menu>
                    <button type="button" className="primary" aria-label={`Start ${key}`} disabled={why !== null} title={why ?? `Start a session for ${key} on ${c.hostname}`} onClick={() => onStart(q.issue, c.companion_id)}>
                      Start
                    </button>
                  </span>
                )}
              </li>
            );
          })}
        </ol>
      )}
    </li>
  );
}

/** One entry of a queued issue's menu. */
function entry(close: () => void, name: string, label: string, off: boolean, act: () => void) {
  return (
    <button
      type="button"
      role="menuitem"
      tabIndex={-1}
      aria-label={name}
      aria-disabled={off || undefined}
      onClick={() => {
        if (!off) {
          close();
          act();
        }
      }}
    >
      {label}
    </button>
  );
}

interface Props extends LaneActions {
  overview: Overview;
  me: Me | null;
}

/**
 * Each companion is a lane (design S13 to S16): who it belongs to, whether its signal flows,
 * the sessions it reports and the issues its owner intends to run there. Your own lanes come
 * first and take drops; everyone else's are read-only.
 */
export function Lanes({ overview, me, ...actions }: Props) {
  const lanes = orderLanes(overview.companions, me);
  const sessions = [...overview.issues.flatMap((i) => i.sessions ?? []), ...(overview.unpinned_sessions ?? [])];
  const titles = new Map((overview.backlog?.issues ?? []).map((i) => [issueKey(i.issue), i.title]));
  const staleMs = (overview.companion_silent_secs ?? DEFAULT_COMPANION_SILENT_SECS) * 1000;
  const fleet = fleetParts(overview);
  if (lanes.length === 0) {
    return <p className="muted">No companions paired yet.</p>;
  }
  return (
    <ul className="plain lanes" data-testid="lanes">
      {lanes.map((c) => (
        <Lane
          key={c.companion_id}
          companion={c}
          own={Boolean(me) && c.user === me?.login}
          sessions={sessions.filter((s) => s.companion_id === c.companion_id)}
          agentLines={overview.agent_lines ?? []}
          queue={(overview.queue ?? []).filter((q) => q.companion_id === c.companion_id).sort((a, b) => a.position - b.position)}
          issues={overview.issues}
          titles={titles}
          staleMs={staleMs}
          fleet={fleet}
          {...actions}
        />
      ))}
    </ul>
  );
}
