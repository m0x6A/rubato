import type { Topic } from "../../protocol.ts";
import { TopicCard } from "./TopicCard.tsx";

/** Topics in their place: the open ones, oldest first, then the settled ones behind one press. */
export function TopicList({ topics, settled = "Settled" }: { topics: Topic[]; settled?: string }) {
  const open = topics.filter((t) => t.state === "open").reverse();
  // Taken back is nothing anyone needs to read again.
  const done = topics.filter((t) => t.state === "settled");
  if (open.length + done.length === 0) {
    return null;
  }
  return (
    <div className="topics" data-testid="topics">
      {open.map((t) => (
        <TopicCard key={t.id} topic={t} />
      ))}
      {done.length > 0 && (
        <details className="fold" data-testid="topics-settled">
          <summary>
            {settled} ({done.length})
          </summary>
          {done.map((t) => (
            <TopicCard key={t.id} topic={t} />
          ))}
        </details>
      )}
    </div>
  );
}
