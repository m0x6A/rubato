import { useId, useState } from "react";
import type { IssueRef, NewTopic, TopicDraft } from "../../protocol.ts";
import { same, useTopics } from "./context.ts";
import { useAct } from "./useAct.ts";

interface Props {
  kind: "question" | "changes" | "review" | "agreement";
  /** What it is about; the server refuses one about nothing. */
  issue?: IssueRef | undefined;
  issues?: IssueRef[] | undefined;
  part?: string | undefined;
  draft?: TopicDraft | undefined;
  /** The headings of the plan, to say which part of it the changes are about. */
  sections?: string[] | undefined;
  /** Who is asked when nobody is chosen, in words. */
  suggested?: string[] | undefined;
  onDone: () => void;
}

const WORDS: Record<Props["kind"], { label: string; send: string; placeholder: string }> = {
  question: { label: "Your question", send: "Ask", placeholder: "One question someone can answer without having followed along" },
  changes: { label: "What should change", send: "Ask for changes", placeholder: "What is missing or wrong, and what you would accept" },
  review: { label: "What should they look at", send: "Ask", placeholder: "The part you are least sure of" },
  agreement: { label: "What both sides hold to", send: "Propose", placeholder: "One or two sentences both plans can point to" },
};

/**
 * Raise a topic (ADR 0093): the words, and only what its kind needs beside them. Who is asked is
 * suggested from the map (ADR 0094) and can be changed.
 */
export function AskForm({ kind, issue, issues, part, draft, sections, suggested = [], onDone }: Props) {
  const id = useId();
  const { view, me, raise } = useTopics();
  const { busy, failed, run } = useAct();
  const [text, setText] = useState("");
  const [options, setOptions] = useState("");
  const [section, setSection] = useState(draft?.section ?? "");
  const others = (view?.members ?? []).filter((m) => !me || !same(m, me.login));
  const [who, setWho] = useState<string[]>(() => others.filter((m) => suggested.some((s) => same(s, m))));
  const words = WORDS[kind];
  // Changes are the draft's owner's to make, and an agreement needs someone to agree with.
  const choosePeople = kind !== "changes" && others.length > 0;
  const can = !busy && text.trim() !== "" && (kind !== "review" || who.length > 0);

  const submit = () =>
    run(async () => {
      const req: Omit<NewTopic, "id"> = { kind, text };
      if (issue) {
        req.issue = issue;
      }
      if (issues?.length) {
        req.issues = issues;
      }
      if (part) {
        req.part = part;
      }
      if (draft) {
        req.draft = { ...draft, section: section || null };
      }
      if (choosePeople && who.length > 0) {
        req.asked_of = who;
      }
      if (kind === "question") {
        req.options = options.split("\n");
      }
      await raise(req);
      onDone();
    });

  return (
    <form
      className="topic-form"
      data-testid={`ask-${kind}`}
      onSubmit={(e) => {
        e.preventDefault();
        if (can) {
          void submit();
        }
      }}
    >
      {draft?.quote && <blockquote className="topic-quote">{draft.quote}</blockquote>}
      <label htmlFor={`${id}-text`}>{words.label}</label>
      <textarea id={`${id}-text`} rows={3} value={text} autoFocus placeholder={words.placeholder} onChange={(e) => setText(e.target.value)} />
      {kind === "changes" && (sections ?? []).length > 0 && (
        <label className="topic-section">
          About
          <select value={section} onChange={(e) => setSection(e.target.value)}>
            <option value="">the whole plan</option>
            {(sections ?? []).map((s) => (
              <option key={s} value={s}>
                {s}
              </option>
            ))}
          </select>
        </label>
      )}
      {kind === "question" && (
        <details className="fold">
          <summary>Offer answers to choose from</summary>
          <label htmlFor={`${id}-options`}>One per line, the one you would pick first</label>
          <textarea id={`${id}-options`} rows={3} value={options} onChange={(e) => setOptions(e.target.value)} />
        </details>
      )}
      {choosePeople && (
        <fieldset className="topic-people">
          <legend>Ask</legend>
          {others.map((m) => (
            <label key={m}>
              <input type="checkbox" checked={who.includes(m)} onChange={(e) => setWho((w) => (e.target.checked ? [...w, m] : w.filter((x) => x !== m)))} /> {m}
            </label>
          ))}
        </fieldset>
      )}
      <div className="topic-acts">
        <button type="submit" className="primary" disabled={!can}>
          {busy ? "Sending…" : words.send}
        </button>
        <button type="button" onClick={onDone}>
          Cancel
        </button>
      </div>
      {failed && (
        <p className="warn" role="alert">
          {failed}
        </p>
      )}
    </form>
  );
}
