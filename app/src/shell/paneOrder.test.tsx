// @vitest-environment jsdom
// The reorder modal: that it draws the pages the list makes, that a card carried across them says
// where it came from, and above all that nothing leaves here except by the button.
//
// jsdom has no layout — every point in one is over nothing at all and every rectangle is zero — so
// the cards answer for their own rectangles and the document for what is under a point. That is the
// same trade `./rowDrag.test` makes, and it is what lets a case put a card exactly where it needs it.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  EMPTY_LAYOUT, openedFrame, openedIn, panesOf, resized, runFrameId, stoodForRun, type Frame, type Layout,
  type Size,
} from "../talk/layout";
import type { Plate as Row, Say } from "../talk/nameplate";
import { PaneOrder } from "./PaneOrder";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** A face with `n` panes opened in one project, all of them at `size`. */
function faceOf(n: number, size: Size = "half"): Layout {
  let layout: Layout = { ...EMPTY_LAYOUT, project: 1 };
  for (let i = 0; i < n; i++) {
    const made = openedFrame(layout, 1, `/work/${i + 1}`);
    layout = i === 0 ? resized(made.layout, made.frame.id, size) : made.layout;
  }
  return layout;
}

/**
 * The drawing, seeded back to the count it replaced.
 *
 * A pane's id is drawn rather than counted (`../talk/layout`), so nothing here could name a pane by
 * the order it was opened in — which is how every case below names one. Seeding it is what lets them
 * go on saying "2" and meaning the second pane opened.
 */
let drawn = 0;

let host: HTMLDivElement;
let root: Root;
let taken: Frame[][];
let closed: number;

beforeEach(() => {
  drawn = 0;
  vi.stubGlobal("crypto", { randomUUID: () => String(++drawn) });
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  taken = [];
  closed = 0;
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});

function draw(
  layout: Layout,
  names: ReadonlyMap<string, string> = new Map(),
  rows: ReadonlyMap<string, () => Row | null> = new Map(),
  says: ReadonlyMap<string, Say> = new Map(),
) {
  act(() => {
    root.render(createElement(PaneOrder, {
      panes: panesOf(layout, layout.project),
      names,
      rows,
      sayOf: (frame: Frame) => says.get(frame.id) ?? null,
      onClose: () => { closed += 1; },
      onOrder: (order: readonly Frame[]) => { taken.push([...order]); },
    }));
  });
}

/** A pane that is drawn, answering with the row its own label is drawn from. */
function reads(frame: string, row: Row): [string, () => Row | null] {
  return [frame, () => row];
}

const cards = () => [...host.querySelectorAll<HTMLElement>(".paneorder__card")];
const ids = () => cards().map((one) => one.dataset.paneCard);
const cardOf = (id: string) => host.querySelector<HTMLElement>(`[data-pane-card="${id}"]`)!;

describe("the pages the modal draws", () => {
  it("cuts the list into the pages the sizes make, the way the face does", () => {
    draw(faceOf(3));
    expect(host.querySelectorAll(".paneorder__page")).toHaveLength(2);
    expect(ids()).toEqual(["1", "2", "3"]);
  });

  it("draws no empty box where a page has room — the cards are the only places", () => {
    draw(faceOf(3));
    const pages = [...host.querySelectorAll(".paneorder__page")];
    expect(pages[1]!.querySelectorAll(".paneorder__card")).toHaveLength(1);
  });

  it("lays a page out at the grid the face is drawn at, with each card on its own box", () => {
    draw(faceOf(2));
    const grid = host.querySelector<HTMLElement>(".paneorder__grid")!;
    expect(grid.className).toContain("workspace__page-grid");
    // Half the page side by side: six of the twelve cells each, both rows.
    expect(cardOf("1").style.gridColumn).toBe("1 / span 6");
    expect(cardOf("2").style.gridColumn).toBe("7 / span 6");
    expect(cardOf("2").style.gridRow).toBe("1 / span 2");
  });

  it("calls a pane what it is called on the face — its name, else the folder it works in", () => {
    draw(faceOf(2), new Map([["1", "agent"]]));
    expect([...host.querySelectorAll(".paneorder__name")].map((one) => one.textContent))
      .toEqual(["agent", "2"]);
  });

  it("says nothing about where a card came from until one has moved", () => {
    draw(faceOf(4));
    expect(host.querySelectorAll(".paneorder__from")).toHaveLength(0);
  });
});

describe("what leaves the modal", () => {
  it("is the order the reader pressed for, and only then", () => {
    draw(faceOf(3));
    act(() => { host.querySelector<HTMLButtonElement>(".btn--primary")!.click(); });
    expect(taken.map((order) => order.map((one) => one.id))).toEqual([["1", "2", "3"]]);
  });

  it("is nothing at all from the button beside it", () => {
    draw(faceOf(3));
    const back = [...host.querySelectorAll<HTMLButtonElement>(".buttonrow .btn")]
      .find((one) => !one.classList.contains("btn--primary"))!;
    act(() => { back.click(); });
    expect(taken).toEqual([]);
    expect(closed).toBe(1);
  });

  it("is nothing at all from Escape", () => {
    draw(faceOf(3));
    act(() => { window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })); });
    expect(taken).toEqual([]);
    expect(closed).toBe(1);
  });

  it("is nothing at all from the backdrop", () => {
    draw(faceOf(3));
    act(() => { host.querySelector<HTMLElement>(".modal__overlay")!.click(); });
    expect(taken).toEqual([]);
    expect(closed).toBe(1);
  });
});

describe("carrying a card", () => {
  /** Two columns of one row: card `1` on the left of the screen, everything else on the right. */
  function laidOut() {
    for (const card of cards()) {
      const left = card.dataset.paneCard === "1" ? 0 : 100;
      card.getBoundingClientRect = () => ({
        top: 0, height: 50, bottom: 50, left, right: left + 100, width: 100,
        x: left, y: 0, toJSON: () => ({}),
      }) as DOMRect;
    }
  }

  /** Press on a card, move to a point, and let go — with the document answering for what is there. */
  async function carry(from: string, to: HTMLElement | null, at: { x: number; y: number }) {
    document.elementFromPoint = () => to;
    await act(async () => {
      cardOf(from).dispatchEvent(new MouseEvent("pointerdown", {
        bubbles: true, button: 0, clientX: 500, clientY: 25,
      }));
      document.dispatchEvent(new MouseEvent("pointermove", { clientX: at.x, clientY: at.y }));
      // One hit test a frame, so the order moves on the frame the move asked for.
      await new Promise((done) => setTimeout(done, 20));
      document.dispatchEvent(new MouseEvent("pointerup", { clientX: at.x, clientY: at.y }));
    });
  }

  it("puts it where the half of the card it was let go over says", async () => {
    draw(faceOf(3));
    laidOut();
    // The near half of the first card, which is the left half at a page drawn across.
    await carry("3", cardOf("1"), { x: 10, y: 25 });
    expect(ids()).toEqual(["3", "1", "2"]);
  });

  it("says which page a card has come off, on every card that crossed one", async () => {
    // Three panes at two a page, and the last one carried to the front: it has come off page two,
    // and the one it pushed over the edge has come off page one. Both crossed a page, so both say
    // so — the card that was pushed is as far from where the reader left it as the carried one.
    draw(faceOf(3));
    laidOut();
    await carry("3", cardOf("1"), { x: 10, y: 25 });
    expect(cardOf("3").querySelector(".paneorder__from")).not.toBeNull();
    expect(cardOf("2").querySelector(".paneorder__from")).not.toBeNull();
    // The one that stayed on its page says nothing, however far along it it has moved.
    expect(cardOf("1").querySelector(".paneorder__from")).toBeNull();
  });

  it("writes nothing on its own — the order still waits for the button", async () => {
    draw(faceOf(3));
    laidOut();
    await carry("3", cardOf("1"), { x: 10, y: 25 });
    expect(taken).toEqual([]);
    act(() => { host.querySelector<HTMLButtonElement>(".btn--primary")!.click(); });
    expect(taken.map((order) => order.map((one) => one.id))).toEqual([["3", "1", "2"]]);
  });

  it("moves nothing where the press never became a drag", async () => {
    draw(faceOf(3));
    laidOut();
    // Two pixels from where it went down, which is inside the slop every gesture here shares.
    await carry("3", cardOf("1"), { x: 502, y: 25 });
    expect(ids()).toEqual(["1", "2", "3"]);
  });
});

describe("what a card says about its pane", () => {
  it("carries the row the pane's own label is drawn from, rather than working one out", () => {
    // The name and the lamp's face are the pane's own answers (`../talk/plate`), so a card and the
    // row above that pane can never come to disagree.
    draw(faceOf(2), new Map(), new Map([
      reads("1", { name: "builder", dot: { hue: 199, face: "lit" }, run: null }),
    ]));
    expect(cardOf("1").querySelector(".paneorder__name")!.textContent).toBe("builder");
    expect(cardOf("1").querySelector(".plate__dot")!.getAttribute("data-face")).toBe("lit");
  });

  it("leaves the lamp out on a pane that is not drawn, there being nothing measuring one", () => {
    // Only the page on the screen has panes mounted on it, and what a card carries is what that
    // pane's own row was measuring. A pane on another page is measured by nothing, so its lamp is
    // out rather than something worked out on its behalf.
    let layout = faceOf(2);
    layout = openedIn(layout, "2", "s-2", "/work/2", null);
    draw(layout);
    expect(cardOf("2").querySelector(".plate__dot")!.getAttribute("data-face")).toBe("out");
  });

  it("says a pane has ended, which its screen cannot", () => {
    // What a finished shell leaves behind looks exactly like one waiting to be typed at.
    let layout = faceOf(2);
    layout = openedIn(layout, "1", "s-1", "/work/1", null);
    draw(layout);
    expect(cardOf("1").querySelector(".paneorder__ended")).toBeNull();
    expect(cardOf("2").querySelector(".paneorder__ended")).not.toBeNull();
  });

  it("says where the run stands on a run's pane, which has no session while Amenbo carries a built-in out", () => {
    // A built-in opens no terminal, so its pane has no session — and is not over for that.
    const { layout } = stoodForRun(faceOf(1), 1, 13);
    const card = runFrameId(13);
    const state = { status: "running" as const, word: "タスク待ち", pauseRequested: false, pauseBeforeNextTask: false, pausableBeforeNextTask: false, why: null, exit: null, errorExit: false, acknowledged: false };
    draw(layout, new Map(), new Map([
      reads(card, {
        name: "test",
        dot: { hue: 199, face: "lit" },
        run: { automation: "test", run: 13, step: "タスクに着手する", automationId: 3, placement: null, box: null, builtin: true, interactive: false, by: null, stepBy: "builtin", cleanRoom: false, command: null, startedAt: null, action: null, task: null, state },
      }),
    ]));
    expect(cardOf(card).querySelector(".paneorder__ended")).toBeNull();
    expect(cardOf(card).querySelector(".paneorder__state")!.textContent).toBe("タスク待ち");
  });

  it("names a run's pane that is not drawn by its automation, and says where the run stands", () => {
    // A pane on another page has no row to read, but what a run's row says is Amenbo's own: the
    // automation and the state of the run. Only the lamp, which is measured, stays out.
    const { layout } = stoodForRun(faceOf(1), 1, 13);
    const card = runFrameId(13);
    const state = { status: "running" as const, word: "実行中", pauseRequested: false, pauseBeforeNextTask: false, pausableBeforeNextTask: false, why: null, exit: null, errorExit: false, acknowledged: false };
    draw(layout, new Map([[card, "place"]]), new Map(), new Map([
      [card, { automation: "nightly", run: 13, step: "build", automationId: 3, placement: null, box: null, builtin: false, interactive: false, by: null, stepBy: null, cleanRoom: false, command: null, startedAt: null, action: null, task: null, state }],
    ]));
    expect(cardOf(card).querySelector(".paneorder__name")!.textContent).toBe("nightly");
    expect(cardOf(card).querySelector(".paneorder__state")!.textContent).toBe("実行中");
    expect(cardOf(card).querySelector(".plate__dot")!.getAttribute("data-face")).toBe("out");
  });

  it("carries the folder the pane works in, beside the name that may be nothing else", () => {
    draw(faceOf(1));
    expect(cardOf("1").querySelector(".paneorder__folder")!.textContent).toBe("/work/1");
  });
});
