// The board's move flourish — a first prototype. When an outside write (AI/CLI) shifts a card's
// status, the card slides from its old column to its new one instead of teleporting. It is a FLIP animation
// (First-Last-Invert-Play): we snapshot every card's screen rect the instant the outside write is reflected,
// let the refetch re-render place the cards at their new positions, then translate each card that changed
// place back to where it was and transition it to identity.
//
// A card changes place when its column, or its order within the column, differs from the render before —
// never because its rect alone moved. A write that leaves the order as it was, a scroll, or a layout that
// shifts for a moment slides nothing.
//
// Everything the effect needs lives in this file plus a `data-flip-id` attribute on the card and one hook call
// in BoardScreen — removal is deleting those three. It builds on nothing else: card positions are drawn by the
// source of truth (the board holds no optimistic state), so this only interpolates between two already-correct
// layouts. Peel it off and cards teleport again, exactly as before.
//
// It is deliberately best-effort and degrades to the current (no-animation) behaviour whenever it cannot do
// better: `prefers-reduced-motion`, a card mounted in only one of the two layouts, a card outside the viewport,
// the card being dragged (a local move, not an outside one), or too many cards moving at once.
import { useCallback, useEffect, useLayoutEffect, useRef, type RefObject } from "react";
import { subscribeStoreChangeReflected } from "../core/snapshot";
import { DROP_ATTR } from "./boardDrag";
import { BOARD_COLUMN_CAP } from "./boardLayout";

// The one flag. Off ≡ removed: no snapshot is taken, no attribute is emitted, and the board behaves exactly as
// it did before this file existed.
export const BOARD_FLIP = true;

// How long a card takes to slide to its new column.
const FLIP_MS = 400;
// A pure backstop, not a tuning knob. The real governor is the viewport guard in planFlip (`intersectsViewport`),
// which animates only cards on screen in either layout — so the count is bounded by the physical viewport, not by
// this number. A status change reflows only two columns (source + dest), so the structural worst case is
// 2 × the column cap; past that is impossible, not merely "too many". Derive it from the cap so the two stay
// linked rather than drifting apart as separate literals.
const FLIP_MAX_CARDS = 2 * BOARD_COLUMN_CAP;
// How long an armed snapshot waits for the refetch re-render to land. Past it the snapshot is dropped unplayed:
// rects that old no longer say where a card was a moment ago.
const FLIP_ARM_WINDOW_MS = 1500;

export interface FlipRect {
  left: number;
  top: number;
  width: number;
  height: number;
}

/** Where a card stands on the board: its column, and its order within that column. */
export interface FlipPlace {
  column: string;
  index: number;
}

export interface FlipMove {
  id: number;
  /** Screen delta from the new position back to the old one — the "Invert" the card starts at. */
  dx: number;
  dy: number;
}

function intersectsViewport(r: FlipRect, vw: number, vh: number): boolean {
  return r.left < vw && r.top < vh && r.left + r.width > 0 && r.top + r.height > 0;
}

/**
 * The cards whose column, or order within the column, differs between two renders. A card in only one of them
 * is entering or leaving the view, not changing place within it, and is left out.
 */
export function reorderedCards(before: Map<number, FlipPlace>, after: Map<number, FlipPlace>): Set<number> {
  const changed = new Set<number>();
  for (const [id, a] of after) {
    const b = before.get(id);
    if (b && (b.column !== a.column || b.index !== a.index)) changed.add(id);
  }
  return changed;
}

/**
 * The pure core: given each card's rect before (`first`) and after (`last`) a write, and the cards that changed
 * place (`reordered`, from `reorderedCards`), decide which cards to slide and by how much. Only a card that
 * changed place slides — the card that changed status and the neighbours whose order its move shifted alike, so
 * the whole shift reads as one motion. A card whose rect moved but whose place did not (a scroll, a card above it
 * growing) stands still. It must be mounted in both layouts, in the viewport in both, and not the one being
 * dragged. The result is clipped to `maxCards` (in DOM order — `last` preserves it) so a burst cannot animate
 * without bound.
 */
export function planFlip(
  first: Map<number, FlipRect>,
  last: Map<number, FlipRect>,
  opts: {
    reordered: ReadonlySet<number>;
    draggingId?: number | null;
    viewport: { width: number; height: number };
    maxCards: number;
  },
): FlipMove[] {
  const { reordered, draggingId, viewport, maxCards } = opts;
  const moves: FlipMove[] = [];
  for (const [id, l] of last) {
    if (!reordered.has(id)) continue; // its place did not change: whatever moved its rect is not a move.
    if (id === draggingId) continue; // a local drag, not an outside move.
    const f = first.get(id);
    if (!f) continue; // not mounted before — a card entering the view, not a move within it.
    const dx = f.left - l.left;
    const dy = f.top - l.top;
    if (dx === 0 && dy === 0) continue; // did not move.
    if (!intersectsViewport(f, viewport.width, viewport.height)) continue;
    if (!intersectsViewport(l, viewport.width, viewport.height)) continue;
    moves.push({ id, dx, dy });
    if (moves.length >= maxCards) break;
  }
  return moves;
}

function prefersReducedMotion(): boolean {
  return typeof window !== "undefined"
    && typeof window.matchMedia === "function"
    && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

function flipCards(board: HTMLElement): { id: number; el: HTMLElement }[] {
  const cards: { id: number; el: HTMLElement }[] = [];
  board.querySelectorAll<HTMLElement>("[data-flip-id]").forEach((el) => {
    const id = Number(el.dataset.flipId);
    if (Number.isFinite(id)) cards.push({ id, el });
  });
  return cards;
}

// Each card's column and its order within it, in DOM order. It reads attributes only, never layout, so it is
// cheap enough to take on every render.
function readPlaces(board: HTMLElement): Map<number, FlipPlace> {
  const m = new Map<number, FlipPlace>();
  const counts = new Map<string, number>();
  for (const { id, el } of flipCards(board)) {
    const column = el.closest(`[${DROP_ATTR}]`)?.getAttribute(DROP_ATTR) ?? "";
    const index = counts.get(column) ?? 0;
    counts.set(column, index + 1);
    m.set(id, { column, index });
  }
  return m;
}

// The translate a card is drawn with right now — mid-slide, the transition's current value.
function translateOf(el: HTMLElement): { x: number; y: number } {
  const t = window.getComputedStyle(el).transform;
  const m = t ? /^matrix(3d)?\((.+)\)$/.exec(t) : null;
  if (!m) return { x: 0, y: 0 };
  const v = m[2].split(",").map(Number);
  const x = m[1] ? v[12] : v[4];
  const y = m[1] ? v[13] : v[5];
  return { x: Number.isFinite(x) ? x : 0, y: Number.isFinite(y) ? y : 0 };
}

// Each card's rect where the layout puts it, without the transform a slide still in flight draws it with — or a
// write landing mid-slide would record a half-way position and slide the card again from there.
function snapshotRects(board: HTMLElement): Map<number, FlipRect> {
  const m = new Map<number, FlipRect>();
  for (const { id, el } of flipCards(board)) {
    const r = el.getBoundingClientRect();
    const t = translateOf(el);
    m.set(id, { left: r.left - t.x, top: r.top - t.y, width: r.width, height: r.height });
  }
  return m;
}

function playMove(board: HTMLElement, move: FlipMove): void {
  const el = board.querySelector<HTMLElement>(`[data-flip-id="${move.id}"]`);
  if (!el) return;
  // Invert: drop the card back at its old position with no transition…
  el.style.willChange = "transform";
  el.style.transition = "none";
  el.style.transform = `translate(${move.dx}px, ${move.dy}px)`;
  // …force the start transform to commit before we play, or the browser coalesces both into a no-op.
  void el.offsetWidth;
  // Play: transition to identity, i.e. the card's real (new) position.
  el.style.transition = `transform ${FLIP_MS}ms cubic-bezier(0.2, 0.8, 0.2, 1)`;
  el.style.transform = "";
  const cleanup = () => {
    el.style.transition = "";
    el.style.transform = "";
    el.style.willChange = "";
    el.removeEventListener("transitionend", cleanup);
  };
  el.addEventListener("transitionend", cleanup);
}

/**
 * Wires the flourish to a board container and returns an `armLocalMove` trigger. It plays the FLIP on two kinds
 * of move: an outside write reflected here (subscribed automatically), and a local status change the caller
 * announces via the returned trigger — the status pull-down calls it just before writing, so a pull-down slides
 * too, while a drag (which never calls it, and is guarded by `draggingId`) still lands instantly. Either way it
 * snapshots the cards' positions, then plays once a render changes some card's column or order against the
 * render before it; only the cards that changed place slide. The snapshot stays armed across renders until then,
 * so the async write has time to land, but no longer than `FLIP_ARM_WINDOW_MS`: a render past that drops it
 * unplayed. Outside Tauri the reflect notification never fires, and a caller may still arm — both are safe and
 * inert.
 */
export function useBoardFlip(boardRef: RefObject<HTMLDivElement | null>, draggingId: number | null): () => void {
  const dragging = useRef(draggingId);
  dragging.current = draggingId;
  const armed = useRef<{ rects: Map<number, FlipRect>; at: number } | null>(null);
  // Every card's place as of the last render, to tell which cards the next one moved.
  const was = useRef<Map<number, FlipPlace> | null>(null);

  // Snapshot "First" now — the board's data is behind an async write, so at this instant the DOM still shows the
  // old layout. Shared by the outside-write subscription and the local-move trigger below.
  const arm = useCallback(() => {
    if (!BOARD_FLIP) return;
    const board = boardRef.current;
    if (!board) return;
    if (prefersReducedMotion()) return;
    armed.current = { rects: snapshotRects(board), at: Date.now() };
  }, [boardRef]);

  useEffect(() => {
    if (!BOARD_FLIP) return;
    return subscribeStoreChangeReflected(arm);
  }, [arm]);

  useLayoutEffect(() => {
    if (!BOARD_FLIP) return;
    const board = boardRef.current;
    if (!board) { armed.current = null; was.current = null; return; }
    const before = was.current;
    const now = readPlaces(board);
    was.current = now;
    const a = armed.current;
    if (!a) return;
    if (Date.now() - a.at > FLIP_ARM_WINDOW_MS) {
      armed.current = null; // the write never changed a card's place in time; its rects are stale now.
      return;
    }
    const reordered = before ? reorderedCards(before, now) : new Set<number>();
    if (reordered.size === 0) return; // no card changed place yet — keep armed for the render still in flight.
    armed.current = null;
    const moves = planFlip(a.rects, snapshotRects(board), {
      reordered,
      draggingId: dragging.current,
      viewport: { width: window.innerWidth, height: window.innerHeight },
      maxCards: FLIP_MAX_CARDS,
    });
    for (const m of moves) playMove(board, m);
  });

  return arm;
}
