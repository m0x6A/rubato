import { type OnPin, useIssueDrop } from "./drop.ts";
import { type DraftMarkLike, type GraphNode, partWarnings, sessionCounts } from "./graph.ts";
import { type PartTraffic, compactRate, health, isRate, quietClass, quietText } from "./traffic.tsx";

interface Props {
  node: GraphNode;
  selected: boolean;
  /** Called when an issue row is dropped on the card. Without it the card takes no drops. */
  onPin?: OnPin | undefined;
  /** Something else is selected and this part is not next to it. */
  dim?: boolean | undefined;
  /** The shared draft adds, changes or removes this part: drawn dashed, with a badge. */
  draft?: DraftMarkLike | undefined;
  /** In the Traffic lens on a fresh report: its calls a minute in and out, or its quiet state (ADR 0083). */
  traffic?: PartTraffic | undefined;
}

/** The badge on a part or seam the draft touches. A draft id is not a map id: it takes no pins. */
export function DraftBadge({ draft }: { draft: DraftMarkLike }) {
  const what = draft.state === "added" ? "draft" : draft.state === "changed" ? "changed in draft" : "removed in draft";
  return (
    <span className="badge draft-badge" title={draft.state === "added" ? "Not on the map yet: it cannot be pinned until the draft is proposed and merged" : undefined}>
      {what} · {draft.author}
    </span>
  );
}

/** A small mark for the part's kind (issue #81): a context is a block, a contract two sheets, an external a dashed ring. */
function KindGlyph({ kind }: { kind: GraphNode["kind"] }) {
  return (
    <svg className="kind-glyph" width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true">
      {kind === "contract" ? (
        <>
          <rect x="1.5" y="3.5" width="8" height="9" rx="1.5" />
          <rect x="4.5" y="1.5" width="8" height="9" rx="1.5" />
        </>
      ) : kind === "external" ? (
        <circle cx="7" cy="7" r="5.5" strokeDasharray="2.4 2" />
      ) : (
        <>
          <rect x="1.5" y="1.5" width="11" height="11" rx="2.5" />
          <rect x="4.5" y="4.5" width="5" height="5" rx="1" />
        </>
      )}
    </svg>
  );
}

/** One part of the map. Renders without React Flow, so it is tested on its own. */
export function PartCard({ node, selected, onPin, dim, draft, traffic }: Props) {
  // A part that exists only in the draft takes no pins (the server would refuse them).
  const { over, handlers } = useIssueDrop<HTMLDivElement>({ kind: "node", id: node.id }, draft?.state === "added" ? undefined : onPin);
  const sessions = sessionCounts(node.sessions);
  const warnings = partWarnings(node);
  // Breathing means a session is working here now; unknown, idle or ended never breathe (AGENTS.md).
  const working = sessions.working ?? 0;
  const rate = traffic !== undefined && isRate(traffic) ? traffic : undefined;
  const quiet = traffic !== undefined && !isRate(traffic) ? traffic : undefined;
  const tone = rate ? `observed health-${health(rate.errors, rate.calls)}` : quiet ? quietClass(quiet) : "";
  const quietWords = quiet ? quietText(quiet) : undefined;
  const classes = ["map-node", node.kind, tone, node.paint ? `paint-${node.paint}` : "", working > 0 ? "work" : "", selected ? "selected" : "", dim ? "dim" : "", draft ? `draft draft-${draft.state}` : "", over ? "drop-over" : ""].filter(Boolean).join(" ");
  return (
    <div className={classes} data-testid={`node-${node.id}`} title={node.description} {...handlers}>
      <div className="title">
        <KindGlyph kind={node.kind} />
        <span className="id">{node.id}</span>
      </div>
      {/* One line under the name (issue #390): what kind of part it is, who works on it now, and how
          many things here call for a person. Everything else is one click away, in the inspector. */}
      <div className="node-line">
        <span className="kind">{node.kind}</span>
        {working > 0 && <span className="node-working">{working} working</span>}
        {warnings.length > 0 && (
          <span className="node-warn" title={warnings.join("\n")} data-testid={`warnings-${node.id}`}>
            <span aria-hidden="true">⚠ {warnings.length}</span>
            <span className="sr-only">
              {warnings.length} thing{warnings.length === 1 ? "" : "s"} to look at
            </span>
          </span>
        )}
        {/* What a screen reader would otherwise have to open the inspector for. */}
        <span className="sr-only">
          {node.issues.length > 0 && ` ${node.issues.length} issue${node.issues.length === 1 ? "" : "s"} pinned here.`}
          {node.planned.length > 0 && ` ${node.planned.length} plan${node.planned.length === 1 ? " names" : "s name"} it.`}
        </span>
        {node.paint && <span className="sr-only">{node.paint} by a plan</span>}
      </div>
      {draft && (
        <div className="badges">
          <DraftBadge draft={draft} />
        </div>
      )}
      {quietWords && (
        <div className="part-quiet" data-testid={`part-quiet-${node.id}`}>
          {quietWords}
        </div>
      )}
      {rate && (
        <div className="part-traffic" data-testid={`part-traffic-${node.id}`} title="Calls a minute into and out of this part, observed over the report's window">
          <span>
            <span aria-hidden="true">↘</span> in <b>{compactRate(rate.in)}</b>
          </span>
          <span>
            <span aria-hidden="true">↗</span> out <b>{compactRate(rate.out)}</b>
          </span>
          <span className="unit">/min</span>
        </div>
      )}
      {over && <div className="drop-hint">Drop to pin here</div>}
    </div>
  );
}
