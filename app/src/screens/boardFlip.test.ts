// The pure decision core of the board move flourish: which cards slide, and by how much. The DOM side
// (snapshotting rects, applying transforms) is pinned in `./boardFlipMotion.test.tsx`; here we pin the guards
// that keep the effect best-effort — changed place, mounted in both layouts, in the viewport, not being dragged,
// and clipped.
import { describe, expect, it } from "vitest";
import { planFlip, reorderedCards, type FlipPlace, type FlipRect } from "./boardFlip";

const VP = { width: 1000, height: 800 };
const rect = (left: number, top: number): FlipRect => ({ left, top, width: 100, height: 60 });

const all = (...ids: number[]) => new Set(ids);

describe("reorderedCards", () => {
  const place = (column: string, index: number): FlipPlace => ({ column, index });

  it("names a card that changed column, and one whose order within its column changed", () => {
    const before = new Map([[1, place("todo", 0)], [2, place("todo", 1)], [3, place("done", 0)]]);
    const after = new Map([[1, place("doing", 0)], [2, place("todo", 0)], [3, place("done", 0)]]);
    expect(reorderedCards(before, after)).toEqual(all(1, 2));
  });

  it("names nothing when every card keeps its column and its order", () => {
    const before = new Map([[1, place("todo", 0)], [2, place("todo", 1)]]);
    expect(reorderedCards(before, new Map(before))).toEqual(all());
  });

  it("leaves out a card in only one of the two renders", () => {
    const before = new Map([[1, place("todo", 0)]]);
    const after = new Map([[1, place("todo", 0)], [2, place("todo", 1)]]);
    expect(reorderedCards(before, after)).toEqual(all());
  });
});

describe("planFlip", () => {
  it("slides a card that changed place, with the delta back to its old position", () => {
    const first = new Map([[1, rect(0, 0)]]);
    const last = new Map([[1, rect(300, 40)]]);
    const moves = planFlip(first, last, { reordered: all(1), viewport: VP, maxCards: 100 });
    expect(moves).toEqual([{ id: 1, dx: -300, dy: -40 }]);
  });

  it("slides a neighbour the move pulled up its column too, so the whole shift reads as one motion", () => {
    // Card 1 crossed columns; card 2 stayed in its column but took the vacated slot — its order changed, so it
    // slides as well.
    const first = new Map([[1, rect(0, 0)], [2, rect(0, 140)]]);
    const last = new Map([[1, rect(300, 40)], [2, rect(0, 70)]]);
    const moves = planFlip(first, last, { reordered: all(1, 2), viewport: VP, maxCards: 100 });
    expect(moves).toEqual([
      { id: 1, dx: -300, dy: -40 },
      { id: 2, dx: 0, dy: 70 },
    ]);
  });

  it("does not slide a card whose rect moved but whose place did not", () => {
    // A scroll, or a card above it growing: card 2 is drawn lower, yet stands where it stood in its column.
    const first = new Map([[1, rect(0, 0)], [2, rect(0, 70)]]);
    const last = new Map([[1, rect(300, 0)], [2, rect(0, 80)]]);
    const moves = planFlip(first, last, { reordered: all(1), viewport: VP, maxCards: 100 });
    expect(moves).toEqual([{ id: 1, dx: -300, dy: 0 }]);
  });

  it("ignores a card that did not move", () => {
    const first = new Map([[1, rect(300, 40)]]);
    const last = new Map([[1, rect(300, 40)]]);
    expect(planFlip(first, last, { reordered: all(1), viewport: VP, maxCards: 100 })).toEqual([]);
  });

  it("ignores a card mounted in only one layout (entering the view, not moving within it)", () => {
    const first = new Map<number, FlipRect>();
    const last = new Map([[1, rect(300, 40)]]);
    expect(planFlip(first, last, { reordered: all(1), viewport: VP, maxCards: 100 })).toEqual([]);
  });

  it("does not animate the card being dragged (a local move, not an outside one)", () => {
    const first = new Map([[1, rect(0, 0)]]);
    const last = new Map([[1, rect(300, 40)]]);
    expect(planFlip(first, last, { reordered: all(1), draggingId: 1, viewport: VP, maxCards: 100 })).toEqual([]);
  });

  it("skips a card that sits outside the viewport in either layout", () => {
    const offscreenFirst = new Map([[1, rect(0, -500)]]); // above the top
    const last = new Map([[1, rect(0, 40)]]);
    expect(planFlip(offscreenFirst, last, { reordered: all(1), viewport: VP, maxCards: 100 })).toEqual([]);

    const first = new Map([[1, rect(0, 40)]]);
    const offscreenLast = new Map([[1, rect(2000, 40)]]); // right of the edge
    expect(planFlip(first, offscreenLast, { reordered: all(1), viewport: VP, maxCards: 100 })).toEqual([]);
  });

  it("clips a burst to maxCards, in DOM order", () => {
    const first = new Map<number, FlipRect>();
    const last = new Map<number, FlipRect>();
    for (let i = 1; i <= 5; i++) {
      first.set(i, rect(0, i * 70));
      last.set(i, rect(300, i * 70));
    }
    const moves = planFlip(first, last, { reordered: all(1, 2, 3, 4, 5), viewport: VP, maxCards: 2 });
    expect(moves.map((m) => m.id)).toEqual([1, 2]);
  });
});
