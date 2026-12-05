// @vitest-environment jsdom
// When the board's cards slide (`./boardFlip`).
//
// **A card slides only when its column, or its order within the column, changed** against the render
// before. A write that leaves the order as it was slides nothing, even when a scroll or a layout that
// shifts for a moment has moved the cards on screen since. **An armed snapshot lives for
// `FLIP_ARM_WINDOW_MS` and no longer**: a render past it drops the snapshot unplayed, whatever it
// changed. **A write landing mid-slide records where the layout puts each card**, not where the slide
// still draws it, so a card that does not change place does not slide again, and one that does slides
// from its laid-out position.
//
// jsdom lays nothing out, so each card is given a rect here: its column across, its order down, less
// how far the board is scrolled, plus the translate a slide in flight draws it with.
import { act, useRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useBoardFlip } from "./boardFlip";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

type Columns = [string, number[]][];

const ORDER = ["todo", "doing", "done"];
let scroll = 0;
const inFlight = new Map<number, { x: number; y: number }>();
let slid: { id: number; transform: string }[] = [];
let arm: () => void = () => {};
let container: HTMLDivElement;
let root: Root;

function Board({ columns }: { columns: Columns }) {
  const board = useRef<HTMLDivElement>(null);
  arm = useBoardFlip(board, null);
  return (
    <div ref={board}>
      {columns.map(([key, ids]) => (
        <div key={key} data-drop-column={key}>
          {ids.map((id) => <div key={id} data-flip-id={id} />)}
        </div>
      ))}
    </div>
  );
}

function draw(columns: Columns) {
  act(() => root.render(<Board columns={columns} />));
}

beforeEach(() => {
  scroll = 0;
  inFlight.clear();
  slid = [];
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(0);
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    const el = this as HTMLElement;
    const column = el.parentElement!;
    const left = ORDER.indexOf(column.dataset.dropColumn!) * 300;
    const top = 100 + Array.prototype.indexOf.call(column.children, el) * 70 - scroll;
    const t = inFlight.get(Number(el.dataset.flipId)) ?? { x: 0, y: 0 };
    return { left: left + t.x, top: top + t.y, width: 280, height: 60 } as DOMRect;
  });
  vi.spyOn(window, "getComputedStyle").mockImplementation((el) => {
    const t = inFlight.get(Number((el as HTMLElement).dataset.flipId));
    return { transform: t ? `matrix(1, 0, 0, 1, ${t.x}, ${t.y})` : "none" } as CSSStyleDeclaration;
  });
  // A slide forces its start transform to commit by reading the card's width: what the card is translated by at
  // that moment is the slide it starts.
  vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockImplementation(function (this: HTMLElement) {
    slid.push({ id: Number(this.dataset.flipId), transform: this.style.transform });
    return 0;
  });
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("useBoardFlip", () => {
  it("slides nothing after a write that keeps the order, though the board was scrolled before the next draw", () => {
    draw([["todo", [1, 2, 3]], ["doing", []]]);
    arm();
    vi.setSystemTime(300);
    draw([["todo", [1, 2, 3]], ["doing", []]]);
    scroll = 10;
    vi.setSystemTime(600);
    draw([["todo", [1, 2, 3]], ["doing", []]]);
    expect(slid).toEqual([]);
  });

  it("slides nothing from a snapshot past its window, though the order changed", () => {
    draw([["todo", [1, 2, 3]], ["doing", []]]);
    arm();
    vi.setSystemTime(1501);
    draw([["todo", [2, 3]], ["doing", [1]]]);
    expect(slid).toEqual([]);
    // Dropped, not kept: the next change of order, with nothing armed for it, slides nothing either.
    draw([["todo", [3]], ["doing", [1, 2]]]);
    expect(slid).toEqual([]);
  });

  it("does not slide again a card that keeps its place when a write lands mid-slide", () => {
    draw([["todo", [1, 2, 3]], ["doing", []]]);
    arm();
    draw([["todo", [2, 3]], ["doing", [1]]]);
    expect(slid.map((s) => s.id)).toEqual([2, 3, 1]);
    slid = [];
    // Still sliding: each drawn short of where the layout puts it.
    inFlight.set(1, { x: -100, y: 10 }).set(2, { x: 0, y: 30 }).set(3, { x: 0, y: 30 });
    arm();
    draw([["todo", [2, 3]], ["doing", [1]]]);
    expect(slid).toEqual([]);
  });

  it("starts a card that changes place mid-slide from where the layout put it, not from the slide's transform", () => {
    draw([["todo", [2, 3]], ["doing", [1]]]);
    inFlight.set(2, { x: 0, y: 30 });
    arm();
    draw([["todo", [3]], ["doing", [1, 2]]]);
    // Card 2 was laid out at (0, 100) and is now at (300, 170); card 3 moved up its column from (0, 170) to (0, 100).
    expect(slid).toEqual([
      { id: 3, transform: "translate(0px, 70px)" },
      { id: 2, transform: "translate(-300px, -70px)" },
    ]);
  });

  it("slides a card that changed column and those whose order in a column changed, and no other", () => {
    draw([["todo", [1, 2, 3]], ["doing", [4]]]);
    arm();
    draw([["todo", [1, 2]], ["doing", [4, 3]]]);
    expect(slid).toEqual([{ id: 3, transform: "translate(-300px, 70px)" }]);
    slid = [];
    arm();
    draw([["todo", [2, 1]], ["doing", [4, 3]]]);
    expect(slid).toEqual([
      { id: 2, transform: "translate(0px, 70px)" },
      { id: 1, transform: "translate(0px, -70px)" },
    ]);
  });
});
