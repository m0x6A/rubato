/**
 * Where along its arrow each seam's labels sit in the By repo grouping (issue #144), as pure
 * functions. React Flow puts a label at the middle of its curve; in the grouping that middle often
 * lies on a part card (a seam that leaves a box crosses the box's last column) or on another
 * label (two curves that cross). So each seam's labels (its chip and the flow labels below it, or
 * a bundle's badge) try points along the curve, from the middle outwards, and take the first that
 * touches no part card and no label placed before them. The flat map
 * places its seam chips the same way.
 */
import type { XY } from "./layout.ts";

export interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** React Flow's control offset for a bezier from a right handle to a left one (`getBezierPath`, curvature 0.25). */
function controlOffset(distance: number): number {
  return distance >= 0 ? 0.5 * distance : 0.25 * 25 * Math.sqrt(-distance);
}

/** The point at `t` of the curve React Flow draws from a right handle at `s` to a left handle at `e`. */
export function bezierAt(s: XY, e: XY, t: number): XY {
  const c1 = { x: s.x + controlOffset(e.x - s.x), y: s.y };
  const c2 = { x: e.x - controlOffset(e.x - s.x), y: e.y };
  const u = 1 - t;
  const a = u * u * u;
  const b = 3 * u * u * t;
  const c = 3 * u * t * t;
  const d = t * t * t;
  return { x: a * s.x + b * c1.x + c * c2.x + d * e.x, y: a * s.y + b * c1.y + c * c2.y + d * e.y };
}

/** Where along the curve a label may go, best first: the middle, then outwards by `step`. */
function outwards(step: number): number[] {
  const out = [0.5];
  for (let d = step; d <= 0.44; d += step) {
    out.push(0.5 - d, 0.5 + d);
  }
  return out;
}
/** Wide steps leave room for those that come later; narrow ones find the last clear spot. */
const COARSE = outwards(0.08);
const FINE = outwards(0.02);

/** One seam's labels, or one bundle's badge: what must stay clear of cards and other labels. */
export interface LabelStack {
  key: string;
  from: string;
  to: string;
  /** Each arrow's sideways shift and its label's size (none for a plain seam arrow). */
  arrows: { offset: number; label: { width: number; height: number } | null }[];
  /** The chip (or badge) on the first arrow, raised by `chipAbove` when that arrow has a label. */
  chip: { width: number; height: number };
  chipAbove: number;
  /** Set when only the chip moves: this seam's words, which stay at the middle of their arrows. The chip keeps clear of them. */
  words?: { offset: number; label: { width: number; height: number } }[];
}

function centred(p: XY, w: number, h: number): Rect {
  return { x: p.x - w / 2, y: p.y - h / 2, width: w, height: h };
}

/** The rectangles of a stack's labels when they sit at `t`. */
export function stackAt(s: LabelStack, from: XY, to: XY, t: number): Rect[] {
  const out: Rect[] = [];
  s.arrows.forEach((a, i) => {
    const p = bezierAt({ x: from.x, y: from.y + a.offset }, { x: to.x, y: to.y + a.offset }, t);
    if (a.label) {
      out.push(centred(p, a.label.width, a.label.height));
    }
    if (i === 0) {
      out.push(centred({ x: p.x, y: p.y - (a.label ? s.chipAbove : 0) }, s.chip.width, s.chip.height));
    }
  });
  return out;
}

function overlap(a: Rect, b: Rect): number {
  const w = Math.min(a.x + a.width, b.x + b.width) - Math.max(a.x, b.x);
  const h = Math.min(a.y + a.height, b.y + b.height) - Math.max(a.y, b.y);
  return w > 0 && h > 0 ? w * h : 0;
}

/** A little room around every rectangle: handles sit a few pixels off a card's edge, and text is measured, not known. */
const MARGIN = 6;

function grow(r: Rect): Rect {
  return { x: r.x - MARGIN, y: r.y - MARGIN, width: r.width + 2 * MARGIN, height: r.height + 2 * MARGIN };
}

/** How many times a label that still touches something may look again, now that the rest are placed. */
const PASSES = 4;
/** Up to this many stacks, more than one order is tried when the first leaves something touching. */
const TRY_ORDERS_UP_TO = 40;

const area = (s: LabelStack) => s.arrows.reduce((sum, a) => sum + (a.label ? a.label.width * a.label.height : 0), s.chip.width * s.chip.height);

/** Covering something is far worse than standing closer to it than the margin. */
const COVERS = 20;
function cost(r: Rect, k: Rect): number {
  const near = overlap(r, grow(k));
  return near === 0 ? 0 : near + COVERS * overlap(r, k);
}

/**
 * The `t` for each stack: the first candidate whose rectangles touch no card and no label already
 * placed; when none is clear, the one that overlaps least. A label placed early cannot know who
 * comes later, so those that still touch another look again; and when that leaves some touching,
 * narrower steps and other orders (those with the fewest spots clear of cards first, the largest
 * first) are tried, and the best of
 * them is kept. Stacks whose ends have no card (not measured yet) keep the middle.
 */
export function placeLabels(stacks: readonly LabelStack[], cards: ReadonlyMap<string, Rect>): Map<string, number> {
  let best = placeInOrder(stacks, cards, COARSE);
  const few = stacks.length <= TRY_ORDERS_UP_TO;
  const orders = [stacks, ...(few ? [(s: LabelStack) => -room(s, cards), area].map((by) => [...stacks].map((s) => ({ s, by: by(s) })).sort((x, y) => y.by - x.by).map(({ s }) => s)) : [])];
  for (const order of orders) {
    for (const steps of [COARSE, FINE]) {
      if (best.cost === 0) {
        return best.at;
      }
      const next = placeInOrder(order, cards, steps);
      if (next.cost < best.cost) {
        best = next;
      }
    }
  }
  return best.at;
}

/** A seam's two ends as React Flow draws them: a right handle on the source, a left one on the target. */
function ends(s: LabelStack, cards: ReadonlyMap<string, Rect>): { from: XY; to: XY } | null {
  const a = cards.get(s.from);
  const b = cards.get(s.to);
  return a && b ? { from: { x: a.x + a.width, y: a.y + a.height / 2 }, to: { x: b.x, y: b.y + b.height / 2 } } : null;
}

/** How many spots along its curve are clear of every card: with few, a stack must choose before the others. */
function room(s: LabelStack, cards: ReadonlyMap<string, Rect>): number {
  const e = ends(s, cards);
  return e ? FINE.filter((t) => stackAt(s, e.from, e.to, t).every((r) => [...cards.values()].every((k) => overlap(r, k) === 0))).length : 0;
}

function placeInOrder(stacks: readonly LabelStack[], cards: ReadonlyMap<string, Rect>, steps: readonly number[]): { at: Map<string, number>; cost: number } {
  const at = new Map<string, number>();
  const solid = [...cards.values()];
  const placed = new Map<string, Rect[]>();
  let total = 0;
  for (let pass = 0; pass < PASSES; pass += 1) {
    let moved = false;
    total = 0;
    for (const s of stacks) {
      const e = ends(s, cards);
      if (!e) {
        at.set(s.key, 0.5);
        continue;
      }
      const { from, to } = e;
      // Its own words show only now and then: worth avoiding, never at the price of covering what always shows.
      const own = (s.words ?? []).map((w) => centred(bezierAt({ x: from.x, y: from.y + w.offset }, { x: to.x, y: to.y + w.offset }, 0.5), w.label.width, w.label.height));
      const others = [...solid, ...[...placed].filter(([key]) => key !== s.key).flatMap(([, rects]) => rects)];
      const costAt = (t: number) => stackAt(s, from, to, t).reduce((sum, r) => sum + others.reduce((n, k) => n + cost(r, k), 0) + own.reduce((n, k) => n + overlap(r, k), 0), 0);
      const was = at.get(s.key);
      let best = was === undefined ? null : { t: was, cost: costAt(was) };
      if (best?.cost === 0) {
        continue;
      }
      for (const t of steps) {
        const c = costAt(t);
        if (!best || c < best.cost) {
          best = { t, cost: c };
        }
        if (c === 0) {
          break;
        }
      }
      moved ||= best!.t !== was;
      total += best!.cost;
      at.set(s.key, best!.t);
      placed.set(s.key, stackAt(s, from, to, best!.t));
    }
    if (!moved || total === 0) {
      break;
    }
  }
  return { at, cost: total };
}

/** Roughly how wide a line of monospace text is: the label is measured by the browser, this is for placing it. */
export function textWidth(chars: number, px: number, padding: number): number {
  return Math.ceil(chars * px * 0.62 + padding);
}
