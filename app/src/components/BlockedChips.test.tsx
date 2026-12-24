// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { BlockedChips } from "./atoms";
import { RefNavProvider, type RefNav } from "../core/refNav";
import type { TaskCard } from "../mock/types";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

function card(over: Partial<TaskCard>): TaskCard {
  return {
    id: 1, title: "t", ref: "#1", notes: "", projectId: null, status: "todo",
    assignee: null, roleId: null, priority: null, due: null, completedAt: null,
    comments: 0, ready: true, blockedBy: [], placement: null, createdBy: null,
    linkedDecisions: [], blockedByDecisions: [], waitingOnValues: [], dimensionValues: [], start: null, notStartedUntil: null, draft: false,
    createdAt: "2026-06-01T09:00:00Z", updatedAt: "2026-06-01T09:00:00Z",
    ...over,
  };
}

const chips = () => Array.from(container.querySelectorAll(".chip--block"));
const glyphs = () => Array.from(container.querySelectorAll(".chip--blockglyph"));
// Which mark a chip drew. The icons carry no text, so the name is read off the svg itself.
const markOf = (el: Element) => el.querySelector("svg")?.getAttribute("data-icon");
const render = (task: TaskCard) => act(() => root.render(createElement(BlockedChips, { task })));
const renderIn = (nav: RefNav, task: TaskCard, compact = false) =>
  act(() => root.render(createElement(RefNavProvider, { value: nav, children: createElement(BlockedChips, { task, compact }) })));
const renderCompact = (task: TaskCard) =>
  act(() => root.render(createElement(BlockedChips, { task, compact: true })));

beforeEach(() => {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("BlockedChips", () => {
  it("shows nothing when ready", () => {
    render(card({ ready: true, blockedBy: [{ id: 2, name: "先行", status: "todo" }] }));
    expect(chips()).toHaveLength(0);
  });

  it("shows incomplete blockers as a barred circle with a count and names them in the tooltip", () => {
    render(card({
      ready: false,
      blockedBy: [{ id: 2, name: "先行A", status: "todo" }, { id: 3, name: "先行B", status: "todo" }],
    }));
    expect(chips()).toHaveLength(1);
    expect(markOf(chips()[0])).toBe("blocked");
    expect(chips()[0].textContent).toContain("2");
    expect(chips()[0].getAttribute("title")).toContain("AMB-T-2 先行A");
    expect(chips()[0].getAttribute("title")).toContain("AMB-T-3 先行B");
    expect(chips()[0].getAttribute("aria-label")).toContain("AMB-T-3 先行B");
  });

  it("shows unsettled basis decisions separately as a warning triangle and names the ref", () => {
    render(card({
      ready: false,
      blockedByDecisions: [{ id: 159, name: "ready を書き込み層で強制", ref: "D-159" }],
    }));
    expect(chips()).toHaveLength(1);
    expect(markOf(chips()[0])).toBe("warning");
    expect(chips()[0].getAttribute("title")).toContain("D-159");
  });

  it("shows a start day that has not come as an hourglass, carrying the day itself rather than a count", () => {
    render(card({ ready: false, notStartedUntil: { kind: "day", day: "2026-08-01" } }));
    expect(chips()).toHaveLength(1);
    expect(markOf(chips()[0])).toBe("hourglass");
    expect(chips()[0].textContent).toContain("2026-08-01");
    expect(chips()[0].getAttribute("title")).toContain("2026-08-01");
  });

  it("carries the time too when the start is an instant", () => {
    const at = new Date(2026, 7, 1, 9, 30).toISOString();
    render(card({ ready: false, notStartedUntil: { kind: "at", at } }));
    expect(chips()[0].textContent).toContain("2026-08-01 09:30");
  });

  it("shows an unfinished creation as a pencil, naming the state rather than a count", () => {
    render(card({ ready: false, draft: true }));
    expect(chips()).toHaveLength(1);
    expect(markOf(chips()[0])).toBe("pencil");
    expect(chips()[0].textContent).toContain("Being created");
    expect(chips()[0].getAttribute("title")).toContain("finish creating it first");
  });

  it("shows values ordered before its own that are not closed as a tag with a count, naming them", () => {
    render(card({
      ready: false,
      waitingOnValues: [{ dimensionId: 7, axis: "リリース", value: "v1" }, { dimensionId: 7, axis: "リリース", value: "v2" }],
    }));
    expect(chips()).toHaveLength(1);
    expect(markOf(chips()[0])).toBe("tag");
    expect(chips()[0].textContent).toContain("2");
    expect(chips()[0].getAttribute("title")).toContain("v1 (リリース), v2 (リリース)");
  });

  it("shows all five when all five hold it back — no reason hides behind another", () => {
    render(card({
      ready: false,
      blockedBy: [{ id: 2, name: "先行", status: "todo" }],
      blockedByDecisions: [{ id: 159, name: "根拠", ref: "D-159" }],
      waitingOnValues: [{ dimensionId: 7, axis: "リリース", value: "v1" }],
      notStartedUntil: { kind: "day", day: "2026-08-01" },
      draft: true,
    }));
    expect(chips()).toHaveLength(5);
  });

  it("shows both when both are present", () => {
    render(card({
      ready: false,
      blockedBy: [{ id: 2, name: "先行", status: "todo" }],
      blockedByDecisions: [{ id: 159, name: "根拠", ref: "D-159" }],
    }));
    expect(chips()).toHaveLength(2);
  });

  it("shows even for in_progress as long as it is not ready (the display condition does not depend on status)", () => {
    render(card({ status: "in_progress", ready: false, blockedBy: [{ id: 2, name: "先行", status: "todo" }] }));
    expect(chips()).toHaveLength(1);
  });

  it("draws the three nobody can pass on the stop step, and the two that resolve themselves on the heed one", () => {
    render(card({
      ready: false,
      blockedBy: [{ id: 2, name: "先行", status: "todo" }],
      blockedByDecisions: [{ id: 159, name: "根拠", ref: "D-159" }],
      waitingOnValues: [{ dimensionId: 7, axis: "リリース", value: "v1" }],
      notStartedUntil: { kind: "day", day: "2026-08-01" },
      draft: true,
    }));
    const stepOf = (mark: string) => {
      const chip = chips().find((c) => markOf(c) === mark);
      return chip?.className.split(" ").find((c) => c.startsWith("step-"));
    };
    expect(stepOf("blocked")).toBe("step-stop");
    expect(stepOf("warning")).toBe("step-stop");
    expect(stepOf("tag")).toBe("step-stop");
    expect(stepOf("hourglass")).toBe("step-heed");
    expect(stepOf("pencil")).toBe("step-heed");
  });
});

describe("BlockedChips naming the one blocker in another column", () => {
  const ROW = 264;
  let undo: () => void;

  /** Lay the chip's row out: a line of its own height, or two once the named text is shown and does not fit. */
  function layOut({ wraps = false, overflows = false } = {}) {
    const named = (row: HTMLElement) => row.querySelector(".chip--block > span:not([hidden])")?.textContent?.includes("AMB-T-");
    const figures: Record<string, (row: HTMLElement) => number> = {
      offsetHeight: (row) => (wraps && named(row) ? 44 : 20),
      clientWidth: () => ROW,
      scrollWidth: (row) => (overflows && named(row) ? ROW + 1 : ROW),
    };
    for (const [name, of] of Object.entries(figures)) {
      Object.defineProperty(container, name, { configurable: true, get: () => of(container) });
    }
  }
  const onBoard = (over: Partial<TaskCard>) =>
    act(() => root.render(createElement(BlockedChips, { task: card({ ready: false, ...over }), nameBlocker: true })));
  const shown = () => {
    const copy = chips()[0].cloneNode(true) as Element;
    copy.querySelectorAll("[hidden]").forEach((el) => el.remove());
    return copy.textContent?.trim();
  };
  const running = { id: 2, name: "先行", status: "in_progress" as const };

  beforeEach(() => {
    const real = globalThis.ResizeObserver;
    undo = () => { globalThis.ResizeObserver = real; };
  });
  afterEach(() => undo());

  it("says the blocker's status and ref, and keeps its name in the tooltip", () => {
    layOut();
    onBoard({ blockedBy: [running] });
    expect(shown()).toBe("Waits on AMB-T-2 (In progress)");
    expect(markOf(chips()[0])).toBe("blocked");
    expect(chips()[0].getAttribute("title")).toContain("AMB-T-2 先行");
  });

  it("keeps the count for a blocker in the card's own column, and for more than one", () => {
    layOut();
    onBoard({ blockedBy: [{ ...running, status: "todo" }] });
    expect(shown()).toBe("1");
    onBoard({ blockedBy: [running, { id: 3, name: "先行B", status: "todo" }] });
    expect(shown()).toBe("2");
  });

  it("keeps the count where the name would make the row taller or run past its edge", () => {
    layOut({ wraps: true });
    onBoard({ blockedBy: [running] });
    expect(shown()).toBe("1");
    layOut({ overflows: true });
    onBoard({ blockedBy: [running] });
    expect(shown()).toBe("1");
  });

  it("measures again when the row changes size", () => {
    let resized = () => {};
    globalThis.ResizeObserver = class {
      constructor(cb: ResizeObserverCallback) { resized = () => cb([], this); }
      observe() {}
      unobserve() {}
      disconnect() {}
    };
    // Not laid out yet, as a card off screen is.
    onBoard({ blockedBy: [running] });
    expect(shown()).toBe("1");
    layOut();
    resized();
    expect(shown()).toContain("AMB-T-2");
    layOut({ wraps: true });
    resized();
    expect(shown()).toBe("1");
  });

  it("is the board's alone: elsewhere the count stands", () => {
    layOut();
    render(card({ ready: false, blockedBy: [running] }));
    expect(chips()[0].textContent?.trim()).toBe("1");
  });
});

describe("BlockedChips compact", () => {
  it("shows only the mark, with no count or chip background", () => {
    renderCompact(card({
      ready: false,
      blockedBy: [{ id: 2, name: "先行A", status: "todo" }, { id: 3, name: "先行B", status: "todo" }],
    }));
    expect(chips()).toHaveLength(0);
    expect(glyphs()).toHaveLength(1);
    expect(markOf(glyphs()[0])).toBe("blocked");
    expect(glyphs()[0].textContent).toBe("");
  });

  it("even mark-only, the tooltip names what is blocking", () => {
    renderCompact(card({
      ready: false,
      blockedByDecisions: [{ id: 159, name: "根拠", ref: "D-159" }],
    }));
    expect(markOf(glyphs()[0])).toBe("warning");
    expect(glyphs()[0].getAttribute("title")).toContain("D-159");
    expect(glyphs()[0].getAttribute("aria-label")).toContain("D-159");
  });

  it("drops the date and keeps the mark, with the day still in the tooltip", () => {
    renderCompact(card({ ready: false, notStartedUntil: { kind: "day", day: "2026-08-01" } }));
    expect(chips()).toHaveLength(0);
    expect(markOf(glyphs()[0])).toBe("hourglass");
    expect(glyphs()[0].textContent).toBe("");
    expect(glyphs()[0].getAttribute("title")).toContain("2026-08-01");
  });

  it("drops the word and keeps the mark for an unfinished creation", () => {
    renderCompact(card({ ready: false, draft: true }));
    expect(chips()).toHaveLength(0);
    expect(markOf(glyphs()[0])).toBe("pencil");
    expect(glyphs()[0].textContent).toBe("");
    expect(glyphs()[0].getAttribute("title")).toContain("finish creating it first");
  });

  it("shows nothing even on a dense surface when ready", () => {
    renderCompact(card({ ready: true, blockedBy: [{ id: 2, name: "先行", status: "todo" }] }));
    expect(glyphs()).toHaveLength(0);
  });
});

describe("BlockedChips waiting on values, as a way to the axis", () => {
  // Closing the value is the only thing that lets the task start, and it is done in the classification
  // panel — so the chip that names the wait is also the press that goes there (`AMB-D-990`).
  const waiting = card({
    ready: false,
    projectId: 3,
    waitingOnValues: [{ dimensionId: 7, axis: "リリース", value: "v1" }, { dimensionId: 7, axis: "リリース", value: "v2" }],
  });

  it("is a button that opens the task's project on the axis of the first value it waits on", () => {
    const opened: string[] = [];
    let bubbled = 0;
    const nav: RefNav = { openDimension: (project, dimension) => opened.push(`${project}:${dimension}`) };
    act(() => root.render(
      createElement("div", { onClick: () => { bubbled += 1; } },
        createElement(RefNavProvider, { value: nav, children: createElement(BlockedChips, { task: waiting }) })),
    ));
    const chip = container.querySelector<HTMLButtonElement>("button.chip--block");
    expect(chip).not.toBeNull();
    expect(markOf(chip!)).toBe("tag");
    expect(chip!.textContent).toContain("2");
    act(() => chip!.click());
    expect(opened).toEqual(["3:7"]);
    // The card under it is a press of its own, which must not also fire.
    expect(bubbled).toBe(0);
  });

  it("stays a mark where there is nowhere to go, or on the dense surfaces", () => {
    renderIn({}, waiting);
    expect(container.querySelector("button.chip--block")).toBeNull();
    expect(chips()).toHaveLength(1);

    renderIn({ openDimension: () => {} }, card({ ...waiting, projectId: null }));
    expect(container.querySelector("button.chip--block")).toBeNull();

    renderIn({ openDimension: () => {} }, waiting, true);
    expect(container.querySelector("button")).toBeNull();
    expect(glyphs()).toHaveLength(1);
  });
});
