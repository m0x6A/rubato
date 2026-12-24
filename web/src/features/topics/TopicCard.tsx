import { type ReactNode, useId, useState } from "react";
import type { Topic, TopicAct } from "../../protocol.ts";
import { relative } from "../../shared/format.ts";
import { uuid } from "../../shared/uuid.ts";
import { same, useTopics, waitsOn } from "./context.ts";
import { useAct } from "./useAct.ts";

const KIND: Record<Topic["kind"], string> = { question: "Question", changes: "Changes asked for", review: "A look asked for", agreement: "Agreement", goal: "Goal" };

const names = (who: string[], me: string | undefined) => who.map((w) => (me && same(w, me) ? "you" : w)).join(", ");

/** The outcome in one string, as `TopicOutcome::said` puts it. */
export function saidOf(t: Topic): string {
  return [t.outcome?.option, t.outcome?.text].filter(Boolean).join(". ");
}

/**
 * One topic (ADR 0093): what is asked and by whom, what was said about it, and the one or two
 * things this person can do with it. `lead` makes its first act the primary one: at most one card
 * of a view has it. `says` is what it wants of the person, where the view knows. A settled topic shows how it ended.
 */
export function TopicCard({ topic: t, lead = false, says, children }: { topic: Topic; lead?: boolean; says?: ReactNode; children?: ReactNode }) {
  const { me, act } = useTopics();
  const { busy, failed, run } = useAct();
  const [told, setTold] = useState<string | null>(null);
  // One box at a time: an answer in one's own words, a reply, or a new wording.
  const [writing, setWriting] = useState<"answer" | "reply" | "reword" | "not_yet" | null>(null);
  const open = t.state === "open";
  const login = me?.login;
  const isMe = (who: string | null | undefined) => Boolean(login && who && same(who, login));
  const raised = isMe(t.asked_by);
  const asked = (t.asked_of ?? []).some(isMe);
  const agreed = (t.agreed ?? []).some(isMe);
  const waits = t.waits_for ?? [];
  // The newest thing whoever asked for changes added: a send names it, so it sends only what was read.
  const read = (t.replies ?? []).filter((r) => same(r.author, t.asked_by)).at(-1)?.id;
  // Something came back to the person who raised it, and nothing else is asked of them.
  const news = me && raised && t.news_at && !waitsOn(t, me.login) ? t.news_at : null;
  const primary = (n: number) => (lead && n === 0 ? "primary" : undefined);
  const go = (a: TopicAct, then?: string) =>
    run(async () => {
      const r = await act(t.id, a);
      setWriting(null);
      if (r.delivered === true) {
        setTold("Sent to your agent.");
      } else if (r.delivered === false) {
        setTold("Kept: your next session on this issue is told.");
      } else {
        setTold(then ?? null);
      }
    });

  return (
    <article className={`topic ${t.kind} ${t.state}`} data-testid={`topic-${t.id}`} data-kind={t.kind}>
      {says}
      <p className="topic-meta">
        {!says && <span className="topic-kind">{KIND[t.kind]} </span>}
        <span className="muted">
          {/* On Needs you the sentence above says who asks what of whom. */}
          {!says && <>{raised ? (t.launch_id ? "your agent" : "you") : t.launch_id ? `${t.asked_by}'s agent` : t.asked_by} · </>}
          {relative(t.at)}
          {/* On Needs you a topic about a part alone is already headed by it. */}
          {t.part && (t.issue || !says) ? ` · ${t.part}` : ""}
          {t.draft ? ` · revision ${t.draft.rev}${t.draft.section ? `, ${t.draft.section}` : ""}` : ""}
        </span>
      </p>
      {t.draft?.quote && <blockquote className="topic-quote">{t.draft.quote}</blockquote>}
      <p className="topic-text">{t.text}</p>
      {t.why && <p className="topic-why muted">{t.why}</p>}
      {(t.replies ?? []).length > 0 && (
        <ol className="plain topic-replies" aria-label="Replies">
          {(t.replies ?? []).map((r) => (
            <li key={r.id}>
              <strong>{isMe(r.author) ? "you" : r.author}</strong> <span className="muted">{relative(r.at)}</span>
              <div className="topic-text">{r.text}</div>
            </li>
          ))}
        </ol>
      )}
      {t.outcome && (
        <p className="topic-outcome" data-testid="topic-outcome">
          {t.kind === "agreement" ? `Agreed by ${names(t.agreed ?? [], login)}` : t.state === "withdrawn" ? "Taken back" : saidOf(t) || (t.kind === "changes" ? "Made" : t.kind === "review" ? "Looked at" : "Done")}
          <span className="muted">
            {" "}
            · {isMe(t.outcome.by) ? "you" : t.outcome.by}, {relative(t.outcome.at)}
          </span>
        </p>
      )}

      {me && open && t.kind === "question" && (
        <div className="topic-acts" role="group" aria-label="Answer">
          {(t.options ?? []).map((o) => (
            <button key={o} type="button" disabled={busy} onClick={() => void go({ act: "answer", option: o }, "Answered.")}>
              {o}
            </button>
          ))}
          <button type="button" className={(t.options ?? []).length === 0 ? primary(0) : "link"} disabled={busy} onClick={() => setWriting("answer")}>
            {(t.options ?? []).length === 0 ? "Answer…" : "Answer in your own words…"}
          </button>
          {/* Said, not shown by a colour: one answer standing out reads as the right one. */}
          {(t.options ?? []).length > 1 && <span className="topic-why muted">{t.launch_id ? (raised ? "Your agent" : `${t.asked_by}'s agent`) : raised ? "You" : t.asked_by} would pick the first.</span>}
        </div>
      )}
      {me && open && t.kind === "changes" && (raised || (t.to_check && waits.some(isMe))) && (
        <div className="topic-acts">
          <button type="button" className={t.to_check ? primary(0) : undefined} disabled={busy} onClick={() => void go({ act: "done" })}>
            The changes are made
          </button>
          {t.to_check && raised && (
            <button type="button" className="link" disabled={busy} onClick={() => setWriting("not_yet")}>
              Not yet…
            </button>
          )}
        </div>
      )}
      {me && open && t.kind === "review" && asked && (
        <div className="topic-acts">
          <button type="button" disabled={busy} onClick={() => void go({ act: "done" })}>
            I have looked
          </button>
        </div>
      )}
      {me && open && t.kind === "agreement" && asked && !agreed && (
        <div className="topic-acts">
          <button type="button" className={primary(0)} disabled={busy} onClick={() => void go({ act: "agree", text: t.text })}>
            Agree
          </button>
          <button type="button" className="link" disabled={busy} onClick={() => setWriting("reword")}>
            Change the wording…
          </button>
        </div>
      )}
      {me && (isMe(t.pass_by) || (open && t.kind === "changes" && asked && !raised && !t.to_check)) && (
        <div className="topic-acts">
          {isMe(t.pass_by) && (
            <button type="button" className={primary(0)} disabled={busy} onClick={() => void go({ act: "pass_on", ...(t.kind === "changes" && read ? { read } : {}) })}>
              {t.kind === "changes" ? "Send to your agent" : "Send the answer to your agent"}
            </button>
          )}
          {open && t.kind === "changes" && !raised && (
            <button type="button" className="link" disabled={busy} onClick={() => void go({ act: "made" })}>
              I have made them
            </button>
          )}
        </div>
      )}
      {news && (
        <div className="topic-acts">
          <button type="button" className={primary(0)} disabled={busy} onClick={() => void go({ act: "seen", up_to: news })}>
            Got it
          </button>
        </div>
      )}
      {children}

      {writing === "answer" && <Box label="Your answer" send="Answer" busy={busy} onCancel={() => setWriting(null)} onSend={(text) => go({ act: "answer", text }, "Answered.")} />}
      {writing === "reword" && <Box label="The wording" send="Propose this wording" start={t.text} busy={busy} note="Everyone is asked to agree again." onCancel={() => setWriting(null)} onSend={(text) => go({ act: "reword", from: t.text, text })} />}
      {writing === "not_yet" && <Box label="What is still missing" send="Not yet" busy={busy} note={`${(t.asked_of ?? [])[0] ?? "The owner"} can send it to their agent again.`} onCancel={() => setWriting(null)} onSend={(text) => go({ act: "not_yet", text })} />}
      {writing === "reply" && <Box label="Your reply" send="Reply" busy={busy} onCancel={() => setWriting(null)} onSend={(text) => go({ act: "reply", id: uuid(), text })} />}

      <p className="topic-foot muted">
        {!says && open && waits.length > 0 && <span data-testid="topic-waits">Waits for {names(waits, login)}</span>}
        {me && open && writing === null && (
          <button type="button" className="link" disabled={busy} onClick={() => setWriting("reply")}>
            Reply…
          </button>
        )}
        {me && t.kind === "agreement" && writing === null && (raised || asked) && (agreed || !open) && (
          <button type="button" className="link" disabled={busy} onClick={() => setWriting("reword")}>
            Change the wording…
          </button>
        )}
        {me && open && raised && writing === null && (
          <button type="button" className="link" disabled={busy} onClick={() => void go({ act: "withdraw" })}>
            Take back
          </button>
        )}
      </p>
      {/* Mounted always, so a screen reader hears what an act did. */}
      <p className="topic-told muted" role="status">
        {told}
      </p>
      {failed && (
        <p className="warn" role="alert">
          {failed}
        </p>
      )}
    </article>
  );
}

/** A box to write in, with its one action and a way out. Ctrl+Enter sends, as in the room. */
export function Box({ label, send, start = "", note, busy, onSend, onCancel }: { label: string; send: string; start?: string; note?: string; busy: boolean; onSend: (text: string) => Promise<unknown>; onCancel: () => void }) {
  const id = useId();
  const [text, setText] = useState(start);
  const can = !busy && text.trim() !== "" && text !== start;
  return (
    <form
      className="topic-form"
      onSubmit={(e) => {
        e.preventDefault();
        if (can) {
          void onSend(text);
        }
      }}
    >
      <label htmlFor={id}>{label}</label>
      <textarea
        id={id}
        rows={3}
        value={text}
        // The person just asked for this box; it is where they type next.
        autoFocus
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
            e.preventDefault();
            e.currentTarget.form?.requestSubmit();
          } else if (e.key === "Escape") {
            e.preventDefault();
            onCancel();
          }
        }}
      />
      {note && <p className="muted">{note}</p>}
      <div className="topic-acts">
        <button type="submit" className="primary" disabled={!can}>
          {send}
        </button>
        <button type="button" onClick={onCancel}>
          Cancel
        </button>
      </div>
    </form>
  );
}
