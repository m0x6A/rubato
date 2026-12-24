import { useState } from "react";
import type { View } from "../../shared/route.ts";
import { relative } from "../../shared/format.ts";
import type { Need, Needs } from "./needs.ts";
import { canNotify, notifyOn, setNotify } from "./notify.ts";
import { TopicCard } from "./TopicCard.tsx";

function Row({ n, lead, onGo }: { n: Need; lead: boolean; onGo: (to: View, need: Need) => void }) {
  const about = (
    <p className="need-about">
      <button type="button" className="link issue-link" onClick={() => onGo(n.to, n)}>
        {n.about}
      </button>
    </p>
  );
  if (n.topic) {
    return (
      <li data-testid={`need-${n.key}`}>
        <TopicCard
          topic={n.topic}
          lead={lead}
          says={
            <>
              {about}
              <p className="need-says">{n.says}</p>
            </>
          }
        >
          {n.topic.draft && (
            <div className="topic-acts">
              <button type="button" className={lead && n.topic.kind === "review" ? "primary" : undefined} onClick={() => onGo(n.to, n)}>
                Open the draft
              </button>
            </div>
          )}
        </TopicCard>
      </li>
    );
  }
  return (
    <li data-testid={`need-${n.key}`}>
      <article className="topic plain-need">
        {about}
        <p className="need-says">
          {n.says} <span className="muted">{relative(n.at)}</span>
        </p>
        <div className="topic-acts">
          <button type="button" className={lead ? "primary" : undefined} onClick={() => onGo(n.to, n)}>
            {n.action}
          </button>
        </div>
      </article>
    </li>
  );
}

/**
 * Needs you (ADR 0093): what other people, and their agents and yours, wait for you to do, the
 * longest wait first, most of it dealt with right here. What any member may take is apart: it is
 * not counted, since nobody is waiting for this person by name.
 */
export function NeedsYou({ needs, loaded, onGo }: { needs: Needs; loaded: boolean; onGo: (to: View, need: Need) => void }) {
  const [notify, setNotifyState] = useState(notifyOn);
  return (
    <section data-testid="needs-you" aria-label="Needs you">
      <h2>Needs you</h2>
      {!loaded ? (
        <p className="muted">Loading…</p>
      ) : needs.you.length === 0 ? (
        <p className="muted" data-testid="needs-nothing">
          Nobody waits for you.
        </p>
      ) : (
        <ul className="plain needs">
          {needs.you.map((n, i) => (
            <Row key={n.key} n={n} lead={i === 0} onGo={onGo} />
          ))}
        </ul>
      )}
      {needs.anyone.length > 0 && (
        <section aria-labelledby="needs-anyone">
          <h3 id="needs-anyone">Anyone can take these</h3>
          <ul className="plain needs" data-testid="needs-anyone">
            {needs.anyone.map((n) => (
              <Row key={n.key} n={n} lead={false} onGo={onGo} />
            ))}
          </ul>
        </section>
      )}
      {needs.others.length > 0 && (
        <details className="fold needs-others" data-testid="needs-others">
          <summary>You wait for others ({needs.others.length})</summary>
          <ul className="plain needs">
            {needs.others.map((n) => (
              <Row key={n.key} n={n} lead={false} onGo={onGo} />
            ))}
          </ul>
        </details>
      )}
      {canNotify() && (
        <p className="muted needs-notify">
          <label>
            <input type="checkbox" checked={notify} onChange={(e) => void setNotify(e.target.checked).then(setNotifyState)} /> Notify me in this browser when something new needs me
          </label>
        </p>
      )}
    </section>
  );
}
