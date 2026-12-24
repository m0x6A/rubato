import { Fragment, useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import type { IssueRef, IssueSummary, Limits, Me, Overview, RoomMessage, SeamNotice } from "../../protocol.ts";
import { ApiError } from "../../shared/api.ts";
import { issueKey, relative } from "../../shared/format.ts";
import { useWebResource } from "../live/index.ts";
import { useTopics } from "../topics/index.ts";
import { type RoomKey, roomApi, roomFailureText } from "./api.ts";
import { Presence } from "./Presence.tsx";
import { VoicePanel, type VoiceHeld } from "./VoicePanel.tsx";

/** `Limits.room_message_max_chars`'s default, for an overview that does not carry the limits. */
export const ROOM_MAX_CHARS = 8000;

/** The branch of an issue's own room, open before there is a plan (`ISSUE_ROOM`, ADR 0093). */
const ISSUE_ROOM = "";

/**
 * The room of an issue: its plan's (ADR 0057), by its draft's branch, else its plan's; before
 * there is either, the issue's own (ADR 0093), whose talk the plan's room shows first.
 */
export function roomFor(issue: IssueSummary): RoomKey {
  return { repo: issue.issue.repo, number: issue.issue.number, branch: issue.draft?.branch ?? issue.plan?.git_ref ?? ISSUE_ROOM };
}

/** The longest message the room takes: the overview's limit when it carries one, else 8000. */
export function roomLimit(overview: Overview): number {
  const n = (overview as Overview & { limits?: Partial<Limits> | null }).limits?.room_message_max_chars;
  return typeof n === "number" && n > 0 ? n : ROOM_MAX_CHARS;
}

/** Characters as the server counts them (Unicode scalar values), not UTF-16 units. */
const chars = (s: string) => [...s].length;
const count = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;

interface Props {
  issue: IssueSummary;
  me: Me | null;
  maxChars: number;
  /** Open another issue on this page; offered for the issues `canOpen` accepts. */
  onOpenIssue?: ((issue: IssueRef) => void) | undefined;
  canOpen?: ((issue: IssueRef) => boolean) | undefined;
  /** Show a seam on the map. */
  onShowSeam?: ((seam: string) => void) | undefined;
  /** Told while this person is in the room's voice channel, and when they leave it. */
  onVoice?: ((held: VoiceHeld | null) => void) | undefined;
  /** The room is what the person is looking at: then what it holds counts as read. */
  active?: boolean | undefined;
}

/**
 * The plan's room (ADR 0057): the team discusses the plan here, and Rubato posts a notice when
 * another plan touches one of its seams. Everyone reads it; anyone logged in posts. An agent
 * joins only when its owner calls it in (PR 11); a message that names it makes a turn, and its
 * reply shows under that message.
 */
export function RoomSection(props: Props) {
  const room = roomFor(props.issue);
  // The issue's own room is read when someone goes to it: opening an issue asks for nothing.
  const [opened, setOpened] = useState(props.active === true);
  if (props.active && !opened) {
    setOpened(true);
  }
  if (room.branch === ISSUE_ROOM && !opened) {
    return null;
  }
  // Keyed by the room, so another issue's room starts with its own list and box.
  return <Room key={`${room.repo}#${room.number}:${room.branch}`} room={room} {...props} />;
}

function Room({ room, issue, me, maxChars, onOpenIssue, canOpen, onShowSeam, onVoice, active = false }: Props & { room: RoomKey }) {
  const heading = useId();
  // The server says `updated` for this room when a message is added.
  const { data, error, reload } = useWebResource({ kind: "room", ...room }, () => roomApi.get(room), roomFailureText);
  const [posted, setPosted] = useState<RoomMessage[]>([]);
  const [sending, setSending] = useState(false);
  const [said, setSaid] = useState<{ text: string; failed: boolean } | null>(null);
  // One post at a time, also for two key presses inside one render.
  const busy = useRef(false);
  // One call-in, answer or dismissal at a time.
  const [acting, setActing] = useState(false);
  const actBusy = useRef(false);

  // A post shows at once; the next read of the room carries it too, so it is kept once.
  const messages = useMemo(() => {
    const read = data?.messages ?? [];
    const have = new Set(read.map((m) => m.id));
    return [...read, ...posted.filter((m) => !have.has(m.id))];
  }, [data, posted]);

  const send = useCallback(
    async (text: string): Promise<boolean> => {
      if (busy.current) {
        return false;
      }
      busy.current = true;
      setSending(true);
      setSaid(null);
      try {
        const added = await roomApi.post({ ...room, text });
        if (added) {
          setPosted((p) => [...p, added]);
        }
        setSaid({ text: "Posted to the room.", failed: false });
        void reload();
        return true;
      } catch (e) {
        // A 401 raised needs-login in `request`; the login page follows.
        if (!(e instanceof ApiError && e.status === 401)) {
          setSaid({ text: `Not posted: ${roomFailureText(e)}`, failed: true });
        }
        return false;
      } finally {
        busy.current = false;
        setSending(false);
      }
    },
    [room, reload],
  );

  const act = useCallback(
    async (run: () => Promise<string>): Promise<boolean> => {
      if (actBusy.current) {
        return false;
      }
      actBusy.current = true;
      setActing(true);
      setSaid(null);
      try {
        setSaid({ text: await run(), failed: false });
        void reload();
        return true;
      } catch (e) {
        if (!(e instanceof ApiError && e.status === 401)) {
          setSaid({ text: `Not done: ${roomFailureText(e)}`, failed: true });
        }
        return false;
      } finally {
        actBusy.current = false;
        setActing(false);
      }
    },
    [reload],
  );

  // An agent's reply goes under the message whose turn it answers; one whose turn is not shown
  // stays in its place.
  const turns = new Set(messages.filter((m) => m.author_kind !== "agent" && m.turn_id).map((m) => m.turn_id as string));
  const isReply = (m: RoomMessage) => m.author_kind === "agent" && !!m.turn_id && turns.has(m.turn_id);
  const replies = new Map<string, RoomMessage[]>();
  for (const m of messages.filter(isReply)) {
    replies.set(m.turn_id as string, [...(replies.get(m.turn_id as string) ?? []), m]);
  }
  const present = (data?.agents ?? []).filter((a) => !a.left_at);
  // Rubato's own notices are one line: they say where to look, and the talk is the team's.
  const notices = messages.filter((m) => m.author_kind === "system");
  const talk = messages.filter((m) => m.author_kind !== "system" && !isReply(m));
  const planned = room.branch !== ISSUE_ROOM;

  // Read when seen: the room is open, the page is in front, and something in it was news.
  const { view: topics } = useTopics();
  const news = (topics?.unread ?? []).some((u) => u.room.repo === room.repo && u.room.number === room.number);
  const loaded = data !== null;
  useEffect(() => {
    if (!active || !loaded || !news) {
      return;
    }
    const seen = () => {
      if (!document.hidden) {
        void roomApi.read(room).catch(() => undefined);
      }
    };
    seen();
    document.addEventListener("visibilitychange", seen);
    return () => document.removeEventListener("visibilitychange", seen);
    // The room is this component's key; `messages.length` reads a message that arrives while it is open.
  }, [active, loaded, news, messages.length]);

  const launched = (issue.sessions ?? []).filter((s) => s.launch_id && s.branch === room.branch);

  return (
    <section className="room" aria-labelledby={heading} data-testid="room">
      <h3 id={heading} className="sr-only">
        Room{planned && <> · <code>{room.branch}</code></>}
      </h3>
      {error && <p className="warn">The room could not be read: {error}</p>}
      {data && planned && me?.voice && (
        <VoicePanel room={room} voice={me.voice} agents={present.map((a) => a.handle)} messages={messages} onPosted={(m) => setPosted((p) => [...p, m])} onHeld={onVoice} />
      )}
      {data && planned && (
        <Presence room={room} me={me} agents={data.agents ?? []} requests={data.requests ?? []} sessions={launched} planOnBranch={issue.plan?.git_ref === room.branch} acting={acting} act={act} />
      )}
      {data === null && messages.length === 0 ? (
        !error && <p className="muted">Loading the room…</p>
      ) : messages.length === 0 ? (
        <p className="muted">{planned ? "No messages yet." : "No messages yet. Think out loud here before there is a plan: the agent that starts on this issue reads what was said."}</p>
      ) : (
        <>
          {notices.length > 0 && (
            <details className="fold room-notices" data-testid="room-notices">
              <summary>
                {count(new Set(notices.map((m) => m.notice?.seam ?? m.id)).size, "seam")} shared with other plans
              </summary>
              <ul className="plain">
                {notices.map((m) => (
                  <li key={m.id} data-testid={`room-message-${m.id}`}>
                    {m.notice ? <Notice n={m.notice} onOpenIssue={onOpenIssue} canOpen={canOpen} onShowSeam={onShowSeam} /> : m.text}
                  </li>
                ))}
              </ul>
            </details>
          )}
          {talk.length > 0 && (
            <ol className="plain room-log" aria-label="Messages in the room">
              {talk.map((m, n) => (
                <Fragment key={m.id}>
                  {n > 0 && !m.before_plan && talk[n - 1]?.before_plan && <li className="room-divider muted">The plan starts here</li>}
                  <Message m={m} replies={m.author_kind !== "agent" && m.turn_id ? (replies.get(m.turn_id) ?? []) : []} />
                </Fragment>
              ))}
            </ol>
          )}
        </>
      )}
      {me && present.length > 0 && (
        <p className="muted room-address-hint" data-testid="room-address-hint">
          To ask an agent, name it: {present.map((a) => `@${a.handle}`).join(", ")}. Its reply shows under your message.
        </p>
      )}
      {me ? <Compose sending={sending} maxChars={maxChars} onSend={send} /> : <p className="muted">Log in to post in the room.</p>}
      <p className="muted room-said" role="status">
        {said && !said.failed ? said.text : ""}
      </p>
      {said?.failed && (
        <p className="warn" role="alert">
          {said.text}
        </p>
      )}
    </section>
  );
}

type Links = Pick<Props, "onOpenIssue" | "canOpen" | "onShowSeam">;

function Message({ m, replies = [] }: { m: RoomMessage; replies?: RoomMessage[] }) {
  const addressed = m.addressed ?? [];
  return (
    <li className={`room-msg ${m.author_kind}`} data-testid={`room-message-${m.id}`}>
      <div className="room-meta">
        <strong className="room-author">{m.author}</strong>
        {m.author_kind === "agent" && <span className="room-kind">agent</span>}
        <time className="muted" dateTime={m.at} title={new Date(m.at).toLocaleString()}>
          {relative(m.at)}
        </time>
        {addressed.length > 0 && <span className="room-addressed">to {addressed.map((h) => `@${h}`).join(", ")}</span>}
      </div>
      <p className="room-text">{m.text}</p>
      {replies.length > 0 && (
        <ol className="plain room-replies" aria-label="Replies to this message">
          {replies.map((r) => (
            <Message key={r.id} m={r} />
          ))}
        </ol>
      )}
    </li>
  );
}

/** What a seam notice is about: the seam both plans touch, and the other plan's issue and branch. */
function Notice({ n, onOpenIssue, canOpen, onShowSeam }: { n: SeamNotice } & Links) {
  const other = issueKey(n.other);
  return (
    <p className="room-notice">
      Both plans touch{" "}
      {onShowSeam ? (
        <button type="button" className="link" aria-label={`seam ${n.seam}`} onClick={() => onShowSeam(n.seam)}>
          {n.seam}
        </button>
      ) : (
        <code>{n.seam}</code>
      )}
      . The other plan:{" "}
      {onOpenIssue && canOpen?.(n.other) ? (
        <button type="button" className="link" onClick={() => onOpenIssue(n.other)}>
          {other}
        </button>
      ) : (
        <a href={`https://github.com/${n.other.repo}/issues/${n.other.number}`} target="_blank" rel="noreferrer">
          {other}
        </a>
      )}{" "}
      on <code>{n.other_branch}</code>.
    </p>
  );
}

function Compose({ sending, maxChars, onSend }: { sending: boolean; maxChars: number; onSend: (text: string) => Promise<boolean> }) {
  const [text, setText] = useState("");
  const box = useRef<HTMLTextAreaElement>(null);
  const id = useId();
  const n = chars(text);
  const over = n - maxChars;
  const can = !sending && text.trim() !== "" && over <= 0;
  const submit = async () => {
    if (!can) {
      return;
    }
    if (await onSend(text)) {
      setText("");
    }
    // The button was disabled while posting; put the person back where they type.
    box.current?.focus();
  };
  return (
    <form
      className="room-compose"
      aria-busy={sending}
      onSubmit={(e) => {
        e.preventDefault();
        void submit();
      }}
    >
      <label htmlFor={`${id}-text`}>Message to the room</label>
      <textarea
        id={`${id}-text`}
        ref={box}
        rows={3}
        value={text}
        readOnly={sending}
        aria-describedby={`${id}-hint ${id}-count`}
        aria-invalid={over > 0 ? true : undefined}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
            e.preventDefault();
            void submit();
          }
        }}
      />
      <div className="room-compose-row">
        <span id={`${id}-hint`} className="muted">
          The whole team reads it · Ctrl+Enter posts
        </span>
        <button type="submit" className="primary" disabled={!can}>
          {sending ? "Posting…" : "Post"}
        </button>
      </div>
      <p id={`${id}-count`} className={over > 0 ? "warn" : "muted"}>
        {over > 0 ? `${count(over, "character")} over the limit of ${maxChars}` : n > maxChars * 0.9 ? `${n} of ${maxChars} characters` : ""}
      </p>
    </form>
  );
}
