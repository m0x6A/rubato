import { type OnPin, useIssueDrop } from "./drop.ts";
import { type DraftMarkLike, type GraphEdge, seamWarnings } from "./graph.ts";
import { health } from "./traffic.tsx";

interface Props {
  seam: GraphEdge;
  selected: boolean;
  onSelect: (id: string) => void;
  /** Called when an issue row is dropped on the chip. Without it the chip takes no drops. */
  onPin?: OnPin | undefined;
  /** The shared draft adds, changes or removes this seam. */
  draft?: DraftMarkLike | undefined;
  /** In the Traffic lens: the rate and error share, or "no calls in 1 h" (ADR 0039). */
  traffic?: string | undefined;
}

/**
 * A seam's label on the map: a button that selects the seam (click, Enter or Space) and the drop
 * target for pinning an issue to it, since React Flow edges take no drops (design S3, S4).
 * Renders without React Flow, so it is tested on its own.
 */
export function SeamChip({ seam, selected, onSelect, onPin, draft, traffic }: Props) {
  const { over, handlers } = useIssueDrop<HTMLButtonElement>({ kind: "seam", id: seam.id }, draft?.state === "added" ? undefined : onPin);
  const plans = seam.openPlans.length;
  const classes = ["seam-chip", "nodrag", "nopan", seam.collision || seam.findings.length ? "collision" : seam.quietFor !== undefined ? "quiet" : plans ? "busy" : "", traffic && seam.traffic && seam.quietFor === undefined ? `live health-${health(seam.traffic.errors, seam.traffic.forward_calls + seam.traffic.reverse_calls)}` : "", selected ? "selected" : "", draft ? `draft draft-${draft.state}` : "", over ? "drop-over" : ""].filter(Boolean).join(" ");
  const pinned = seam.issues.length;
  const warnings = seamWarnings(seam);
  return (
    <button
      type="button"
      className={classes}
      data-testid={`seam-${seam.id}`}
      aria-pressed={selected}
      title={`Seam ${seam.from} → ${seam.to}, owned by ${seam.owner}${seam.carries ? `: ${seam.carries}` : ""}${warnings.length ? `\n⚠ ${warnings.join("\n⚠ ")}` : ""}`}
      onClick={(e) => {
        e.stopPropagation();
        onSelect(seam.id);
      }}
      {...handlers}
    >
      {seam.id}
      {draft && ` · ${draft.state === "added" ? "draft" : draft.state === "changed" ? "changed in draft" : "removed in draft"} · ${draft.author}`}
      {/* One mark for trouble, with how much of it (issue #390); what it is, and the plans and
          issues that merely touch the seam, are in the inspector and said to a screen reader. */}
      {warnings.length > 0 && <span className="chip-warn" aria-hidden="true">{` ⚠ ${warnings.length}`}</span>}
      {traffic && (
        <span className="chip-traffic">
          <span className="sr-only"> · </span>
          {traffic}
        </span>
      )}
      <span className="sr-only">
        {plans > 0 && ` ${plans} open plan${plans === 1 ? "" : "s"}.`}
        {pinned > 0 && ` ${pinned} issue${pinned === 1 ? "" : "s"}.`}
        {warnings.map((w) => ` ${w}.`)}
      </span>
    </button>
  );
}
