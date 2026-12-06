// @vitest-environment jsdom
// What the picture of the placements puts on the screen (`AMB-T-5255`). Where each thing goes is
// `automationLayout.test.ts`'s; this is what a reader can press and read.
//
// What these guard: **a spot is a button carrying the name of the action standing there**
// (`AMB-D-949`), which is what the panel beside the picture is opened from (`AMB-T-5256`); **a `+`
// stands on every edge**, shown while its line is pointed at or goes into or out of the picked box, and is held shut while nothing is
// listening for the press, so one never lands on nothing; **where a run opens is marked on the box**; **a spot a required input does not
// reach names that input** rather than only turning red; and **an automation with nothing on it says
// so in words**.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { t, tf } from "../core/i18n";
import { AutomationPicture } from "./AutomationPicture";
import { whenLine } from "./AutomationTrigger";
import { automationGraph, TAKES_INSET, type PicGraph } from "./automationLayout";
import type { AutomationDetailDto, AutomationPlacementDto, AutomationTriggerDto } from "../bindings/bindings";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

function step(
  over: Partial<AutomationPlacementDto> & { id: number; name: string },
): AutomationPlacementDto {
  return {
    actionId: 900 + over.id,
    global: false,
    prompt: "",
    interactive: false,
    reportToTask: false,
    showHistory: true,
    showNotes: true,
    showDecisions: true,
    showComments: true,
    exits: [{ id: over.id * 10, name: "完了", outputs: [{ name: "task", kind: "task_take", required: true }] }],
    inputs: [],
    settings: [],
    steps: [],
    ...over,
  };
}

/** An automation's whole picture, started at `entryId` (the first box unless said otherwise). */
function detail({ entryId = 1, ...over }: Partial<AutomationDetailDto> & { entryId?: number } = {}): PicGraph {
  const whole = automationGraph({
    id: 7,
    projectId: 1,
    name: "Morning round",
    notes: "",
    archived: false,
    triggers: [],
    roles: [],
    placements: [step({ id: 1, name: "Take the next task" })],
    edges: [],
    wires: [],
    maxHeadcount: 10,
    maxRunLimit: 100,
    failureValues: [],
    heldBy: [],
    unsaved: false,
    saveBlocks: [],
    ...over,
  })!;
  return { ...whole, entryId };
}

async function render(props: Parameters<typeof AutomationPicture>[0]) {
  await act(async () => {
    root.render(createElement(AutomationPicture, props));
  });
}

const nodes = () => [...container.querySelectorAll<HTMLButtonElement>(".autopic__node")];
const plusses = () => [...container.querySelectorAll<HTMLButtonElement>(".autopic__plus")];

beforeEach(() => {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("the picture of the steps", () => {
  /// The screen puts its "+ first …" where the picture would be, so an empty one says nothing itself.
  it("draws nothing where there is nothing to draw", async () => {
    await render({ graph: detail({ placements: [] }) });
    expect(container.textContent).toBe("");
    expect(nodes()).toHaveLength(0);
  });

  it("draws a step as a button carrying its name, and hands its id back when pressed", async () => {
    const onPickBox = vi.fn();
    await render({ graph: detail(), onPickBox });
    expect(nodes()[0]!.textContent).toContain("Take the next task");
    await act(async () => {
      nodes()[0]!.click();
    });
    expect(onPickBox).toHaveBeenCalledWith(1);
  });

  it("holds a step shut while nothing is listening for the press", async () => {
    await render({ graph: detail() });
    expect(nodes()[0]!.disabled).toBe(true);
  });

  it("marks the step whose contents are being shown", async () => {
    await render({ graph: detail(), selectedBoxId: 1, onPickBox: vi.fn() });
    expect(nodes()[0]!.getAttribute("aria-pressed")).toBe("true");
    expect(nodes()[0]!.className).toContain("autopic__node--on");
  });

  /// A run's pane sends the reader here with the box it stopped at picked (`AMB-T-5594`).
  it("brings a box picked out of sight to the middle until the reader moves, and leaves one in sight", async () => {
    // jsdom lays nothing out, so the observer is stood in by one whose answer the test gives. An
    // observer let go answers no more, as the real one does.
    const watched: { box: Element; answer: (ratio: number, height?: number) => void }[] = [];
    const wasObserver = globalThis.IntersectionObserver;
    globalThis.IntersectionObserver = class {
      private gone = false;
      constructor(private readonly call: IntersectionObserverCallback) {}
      observe(box: Element) {
        watched.push({
          box,
          answer: (ratio, height = 40) => {
            if (this.gone) return;
            this.call(
              [{ intersectionRatio: ratio, boundingClientRect: { height } } as IntersectionObserverEntry],
              this as never,
            );
          },
        });
      }
      unobserve() {}
      disconnect() {
        this.gone = true;
      }
    } as never;
    // Something taking a size is stood in the same way: the test says when it happens, and to what.
    const sizes: { what: Element; tell: () => void }[] = [];
    const sizeOf = (what: Element) => sizes.filter((one) => one.what === what).pop()!.tell;
    const wasSize = globalThis.ResizeObserver;
    globalThis.ResizeObserver = class {
      private gone = false;
      constructor(private readonly call: ResizeObserverCallback) {}
      observe(what: Element) {
        sizes.push({
          what,
          tell: () => {
            if (!this.gone) this.call([], this as never);
          },
        });
      }
      disconnect() {
        this.gone = true;
      }
    } as never;
    const moved: [Element, ScrollIntoViewOptions | undefined][] = [];
    const wasScroll = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = function scrollIntoView(this: Element, how?: ScrollIntoViewOptions) {
      moved.push([this, how]);
    } as never;
    try {
      await render({ graph: null, selectedBoxId: 1, onPickBox: vi.fn() });
      expect(watched).toHaveLength(0);
      await render({ graph: detail(), selectedBoxId: 1, onPickBox: vi.fn() });
      expect(watched.map((one) => one.box)).toEqual([nodes()[0]]);
      watched[0]!.answer(0.5);
      expect(moved).toEqual([[nodes()[0], { block: "center", inline: "nearest" }]]);
      // Drawn again with the same pick, the watch is not set up again.
      await render({ graph: detail(), selectedBoxId: 1, onPickBox: vi.fn() });
      expect(watched).toHaveLength(1);
      // Picked again, and wholly in sight this time: it stays where it is.
      await render({ graph: detail(), onPickBox: vi.fn() });
      await render({ graph: detail(), selectedBoxId: 1, onPickBox: vi.fn() });
      watched[1]!.answer(1);
      expect(moved).toHaveLength(1);
      // Seen whole, then pushed down by a band that lands after it (`AMB-T-5595`): brought back.
      watched[1]!.answer(0.3);
      expect(moved).toHaveLength(2);
      // Brought into sight and pushed out again by the next band: brought back again.
      watched[1]!.answer(1);
      watched[1]!.answer(0.3);
      expect(moved).toHaveLength(3);
      // On a face not shown yet it has no size, and the watch waits rather than moving or ending.
      // Out of sight at both of the observer's looks, the box crosses nothing and the observer stays
      // silent, so the box taking a size asks it again, and its fresh answer moves the box.
      await render({ graph: detail(), onPickBox: vi.fn() });
      await render({ graph: detail(), selectedBoxId: 1, onPickBox: vi.fn() });
      watched[2]!.answer(0, 0);
      expect(moved).toHaveLength(3);
      sizeOf(nodes()[0]!)();
      expect(watched).toHaveLength(4);
      watched[3]!.answer(0);
      expect(moved).toHaveLength(4);
      // A band landing over the board changes the page beside the picture without touching the box:
      // asked again.
      const band = document.body.insertBefore(document.createElement("div"), container);
      await act(async () => {});
      expect(watched.length).toBeGreaterThan(4);
      watched[watched.length - 1]!.answer(0.3);
      expect(moved).toHaveLength(5);
      // The band growing after it landed is its size changing, and asks again as well.
      const landed = watched.length;
      sizeOf(band)();
      expect(watched).toHaveLength(landed + 1);
      watched[watched.length - 1]!.answer(0.3);
      expect(moved).toHaveLength(6);
      band.remove();
      // A terminal writing its output into a pane beside the picture asks nothing: none of it moves
      // the box, and asking at each write made typing in the terminal slow.
      const pane = document.body.appendChild(document.createElement("div"));
      const rows = pane.appendChild(document.createElement("div"));
      await act(async () => {});
      const written = watched.length;
      rows.appendChild(document.createElement("span")).textContent = "$ ls";
      rows.firstChild!.textContent = "$ ls -la";
      await act(async () => {});
      expect(watched).toHaveLength(written);
      pane.remove();
      // The reader's own wheel ends the watch: where the screen stands is theirs from then on.
      await render({ graph: detail(), onPickBox: vi.fn() });
      await render({ graph: detail(), selectedBoxId: 1, onPickBox: vi.fn() });
      const last = watched.length;
      watched[last - 1]!.answer(1);
      window.dispatchEvent(new Event("wheel"));
      watched[last - 1]!.answer(0.3);
      expect(moved).toHaveLength(6);
    } finally {
      globalThis.IntersectionObserver = wasObserver;
      globalThis.ResizeObserver = wasSize;
      Element.prototype.scrollIntoView = wasScroll;
    }
  });

  it("stands a + on every edge, shut while nothing is listening for the press", async () => {
    const one = detail({
      placements: [step({ id: 1, name: "take" }), step({ id: 2, name: "work", exits: [{ id: 20, name: "完了", outputs: [] }] })],
      edges: [
        { id: 1, fromId: 1, exitName: "完了", toId: 2, ends: "go" },
        { id: 2, fromId: 2, exitName: "完了", ends: "done" },
      ],
    });
    await render({ graph: one });
    expect(plusses()).toHaveLength(2);
    expect(plusses()[0]!.disabled).toBe(true);
    expect(plusses()[0]!.getAttribute("aria-label")).toBe(t("auto.pic.insert"));

    const onInsert = vi.fn();
    await render({ graph: one, onInsert });
    await act(async () => {
      plusses()[0]!.click();
    });
    expect(onInsert).toHaveBeenCalledWith(1);
  });

  /// One on every line all the time crowded the picture (`AMB-T-5697`): the `+` shows while its line is
  /// pointed at, and is a button the whole time, so Tab still reaches it.
  it("shows a line's + while the line is pointed at, and only that line's", async () => {
    const one = detail({
      placements: [step({ id: 1, name: "take" }), step({ id: 2, name: "work", exits: [{ id: 20, name: "完了", outputs: [] }] })],
      edges: [
        { id: 1, fromId: 1, exitName: "完了", toId: 2, ends: "go" },
        { id: 2, fromId: 2, exitName: "完了", ends: "done" },
      ],
    });
    await render({ graph: one, onInsert: vi.fn() });
    const near = () => plusses().map((plus) => plus.className.includes("autopic__plus--near"));
    expect(near()).toEqual([false, false]);
    expect(plusses().every((plus) => plus.tabIndex === 0 && !plus.disabled)).toBe(true);

    const hits = [...container.querySelectorAll(".autopic__hit")];
    expect(hits).toHaveLength(2);
    await act(async () => {
      hits[1]!.dispatchEvent(new MouseEvent("mouseover", { bubbles: true, relatedTarget: document.body }));
    });
    expect(near()).toEqual([false, true]);
    await act(async () => {
      hits[1]!.dispatchEvent(new MouseEvent("mouseout", { bubbles: true, relatedTarget: document.body }));
    });
    expect(near()).toEqual([false, false]);
  });

  /// A `+` only a pointer brings up is one nobody finds (`AMB-D-1003`): the lines into and out of the
  /// picked box show theirs all the time, and the others still wait to be pointed at.
  it("shows the + on the lines into and out of the picked box, and on no others", async () => {
    const three = detail({
      placements: [
        step({ id: 1, name: "take" }),
        step({ id: 2, name: "work" }),
        step({ id: 3, name: "close", exits: [{ id: 30, name: "完了", outputs: [] }] }),
      ],
      edges: [
        { id: 1, fromId: 1, exitName: "完了", toId: 2, ends: "go" },
        { id: 2, fromId: 2, exitName: "完了", toId: 3, ends: "go" },
        { id: 3, fromId: 3, exitName: "完了", ends: "done" },
      ],
    });
    const shown = () => plusses().filter((plus) => plus.className.includes("autopic__plus--near")).length;

    await render({ graph: three, onInsert: vi.fn() });
    expect(plusses()).toHaveLength(3);
    expect(shown()).toBe(0);

    await render({ graph: three, onInsert: vi.fn(), selectedBoxId: 1, onPickBox: vi.fn() });
    expect(shown()).toBe(1);

    await render({ graph: three, onInsert: vi.fn(), selectedBoxId: 2, onPickBox: vi.fn() });
    expect(shown()).toBe(2);

    await render({ graph: three, onInsert: vi.fn(), selectedBoxId: 3, onPickBox: vi.fn() });
    expect(shown()).toBe(2);
  });

  /// The wires took the right of the picture and crossed the tops of the boxes (`AMB-D-1001`): they
  /// are read in the panel, and the picture draws and names none of them, whatever is picked.
  it("draws and names no wire, whichever box is picked", async () => {
    const one = detail({
      placements: [
        step({ id: 1, name: "take" }),
        step({ id: 2, name: "work", exits: [{ id: 20, name: "完了", outputs: [] }] }),
        step({ id: 3, name: "close", inputs: [{ name: "task", kind: "task_take", required: true }] }),
      ],
      edges: [
        { id: 1, fromId: 1, exitName: "完了", toId: 2, ends: "go" },
        { id: 2, fromId: 2, exitName: "完了", toId: 3, ends: "go" },
      ],
      wires: [{ id: 5, fromId: 1, fromExitName: "完了", fromPortName: "task", toId: 3, toPortName: "task" }],
    });
    const words = () => [...container.querySelectorAll("text.autopic__word")].map((one) => one.textContent);
    for (const picked of [undefined, 1, 2, 3]) {
      await render({ graph: one, onPickBox: vi.fn(), selectedBoxId: picked });
      // The two edges; the last box's way out says nothing yet and hangs dashed on its own.
      expect(container.querySelectorAll("polyline.autopic__line:not(.autopic__line--open)")).toHaveLength(2);
      expect(words().some((word) => word?.includes("task"))).toBe(false);
    }
  });

  it("names the action standing at a spot, and the required input nothing reaches", async () => {
    const one = detail({
      placements: [
        step({ id: 1, name: "take" }),
        step({
          id: 2,
          name: "Review",
          actionId: 4,
          exits: [{ id: 20, name: "完了", outputs: [] }],
          inputs: [{ name: "draft", kind: "file", required: true }],
        }),
      ],
      edges: [{ id: 1, fromId: 1, exitName: "完了", toId: 2, ends: "go" }],
    });
    await render({ graph: one });
    const review = nodes().find((node) => node.textContent?.includes("Review"))!;
    expect(review.className).toContain("autopic__node--unfed");
    // A mark with the count; the names it is missing are said on hover, and the second line keeps
    // saying where the action comes from.
    const mark = review.querySelector(".autopic__unfed")!;
    expect(mark.textContent).toBe("1");
    expect(mark.getAttribute("title")).toBe(tf("auto.pic.unfed", { names: "draft" }));
    expect(review.querySelector(".autopic__lib")?.textContent).toBe(t("auto.actions.reachProject"));
    expect(nodes()[0]!.querySelector(".autopic__unfed")).toBeNull();
  });

  /// An action with nothing in it cannot be started on, which the box says as a dashed outline and a
  /// mark — never for a built-in, which Amenbo carries out itself.
  it("marks the action with nothing in it, and not one with a step or a built-in", async () => {
    const one = detail({
      placements: [
        step({ id: 1, name: "hollow" }),
        step({ id: 2, name: "full", steps: [{ stepId: 5, name: "do", interactive: false, script: false, builtin: false, cleanRoom: false }] }),
        step({ id: 3, name: "take_task", builtin: "take_task" }),
      ],
    });
    await render({ graph: one });
    const box = (name: string) => nodes().find((node) => node.textContent?.includes(name))!;
    expect(box("hollow").className).toContain("autopic__node--empty");
    expect(box("hollow").textContent).toContain(t("auto.pic.emptyMark"));
    expect(box("full").className).not.toContain("autopic__node--empty");
    expect(nodes().filter((node) => node.className.includes("autopic__node--empty"))).toHaveLength(1);
  });

  /// An action made on the spot and still being made says so, and not that it is empty: having
  /// nothing in it yet is what being made means (`AMB-D-1005`).
  it("marks the action still being made, in place of empty", async () => {
    const one = detail({
      placements: [step({ id: 1, name: "making", draft: true }), step({ id: 2, name: "hollow" })],
    });
    await render({ graph: one });
    const box = (name: string) => nodes().find((node) => node.textContent?.includes(name))!;
    expect(box("making").className).toContain("autopic__node--draft");
    expect(box("making").textContent).toContain(t("chip.draft"));
    expect(box("making").className).not.toContain("autopic__node--empty");
    expect(box("hollow").className).not.toContain("autopic__node--draft");
  });

  /// A box standing on an older version than its action's newest says which, since Amenbo never moves
  /// it by itself (`AMB-D-1000`) — never for a built-in, whose placement nobody moves.
  it("marks the box standing on an older version, and not the newest or a built-in", async () => {
    const one = detail({
      placements: [
        step({ id: 1, name: "old", version: 2, latestVersion: 3 }),
        step({ id: 2, name: "new", version: 3, latestVersion: 3 }),
        step({ id: 3, name: "take_task", builtin: "take_task", version: 1, latestVersion: 2 }),
      ],
    });
    await render({ graph: one });
    const box = (name: string) => nodes().find((node) => node.textContent?.includes(name))!;
    const mark = box("old").querySelector(".autopic__behindmark")!;
    expect(mark.textContent).toBe(tf("auto.pic.behindMark", { version: 2 }));
    expect(mark.getAttribute("title")).toBe(tf("auto.pic.behind", { version: 2, latest: 3 }));
    expect(box("new").querySelector(".autopic__behindmark")).toBeNull();
    expect(nodes().filter((node) => node.querySelector(".autopic__behindmark") !== null)).toHaveLength(1);
  });

  /// A box Amenbo put on for the reader says so, and what it is there for, so it is not taken for one
  /// the reader put there themselves (`AMB-T-5797`).
  it("marks a box put on for the reader, and says what it is there for", async () => {
    const one = detail({
      placements: [step({ id: 1, name: "write" }), step({ id: 2, name: "close" })],
    });
    // The screen hands the boxes it put on to the picture's graph (`automationGraph`), which marks them.
    const marked = { ...one, boxes: one.boxes.map((box) => (box.id === 2 ? { ...box, forYou: true } : box)) };
    await render({ graph: marked });
    const box = (name: string) => nodes().find((node) => node.textContent?.includes(name))!;
    expect(box("close").textContent).toContain(t("auto.pic.placedForYou"));
    expect(box("close").textContent).toContain(t("auto.pic.placedForYouWhy"));
    expect(box("write").textContent).not.toContain(t("auto.pic.placedForYou"));
  });

  /// Which box a launch enters by cannot be read off the lines: two stretches nothing joins are
  /// drawn the same, so the box says it.
  it("marks the placement a run opens, and only that one", async () => {
    const one = detail({
      placements: [
        step({ id: 1, name: "take" }),
        step({ id: 2, name: "work", exits: [{ id: 20, name: "完了", outputs: [] }] }),
      ],
      edges: [{ id: 1, fromId: 1, exitName: "完了", toId: 2, ends: "go" }],
      entryId: 2,
    });
    await render({ graph: one });
    const marked = nodes().filter((node) => node.querySelector(".autopic__entry") !== null);
    expect(marked).toHaveLength(1);
    expect(marked[0]!.textContent).toContain("work");
    expect(marked[0]!.textContent).toContain(t("auto.pic.entry"));
  });

  it("marks nothing while no placement is named the entry", async () => {
    await render({ graph: { ...detail(), entryId: undefined } });
    expect(container.querySelectorAll(".autopic__node .autopic__entry")).toHaveLength(0);
  });

  it("outlines the span of one task and names it", async () => {
    await render({ graph: detail() });
    expect(container.querySelectorAll(".autopic__lap")).toHaveLength(1);
    expect(container.textContent).toContain(t("auto.pic.lap"));
  });
});

describe("what a step's card says it takes in and hands on (AMB-T-5798)", () => {
  // Two steps: the first reads what the action was handed and hands on a theme, which the second reads.
  function action(): PicGraph {
    return {
      ...detail({
        placements: [
          step({
            id: 1,
            name: "Ask for a theme",
            inputs: [{ name: "topic", kind: "value", required: true }],
            exits: [{ id: 10, name: "完了", outputs: [{ name: "theme", kind: "value", required: true }] }],
          }),
          step({
            id: 2,
            name: "Write it up",
            inputs: [{ name: "theme", kind: "value", required: true }],
            exits: [{ id: 20, name: "完了", outputs: [] }],
          }),
        ],
        edges: [{ id: 1, fromId: 1, exitName: "完了", toId: 2, ends: "go" }],
        wires: [
          { id: 1, fromId: 0, fromPortName: "topic", toId: 1, toPortName: "topic" },
          { id: 2, fromId: 1, fromExitName: "完了", fromPortName: "theme", toId: 2, toPortName: "theme" },
        ],
      }),
      boundary: { inputs: [{ name: "topic", kind: "value", required: true }], exits: [] },
    };
  }
  const io = (at: number) => [...nodes()[at]!.querySelectorAll(".autopic__iopart")].map((one) => one.textContent);

  it("names each input with where it comes from, and each output, on an action's picture", async () => {
    await render({ graph: action() });
    expect(io(0)).toEqual([
      tf("auto.pic.ioIn", { names: tf("auto.pic.ioFromAction", { name: "topic" }) }),
      tf("auto.pic.ioOut", { names: "theme" }),
    ]);
    expect(io(1)).toEqual([tf("auto.pic.ioIn", { names: tf("auto.pic.ioFrom", { name: "theme", no: 1 }) })]);
  });

  it("names an input nothing reaches by its name alone, and says nothing for a step with neither", async () => {
    const graph = action();
    await render({ graph: { ...graph, wires: [] } });
    expect(io(1)).toEqual([tf("auto.pic.ioIn", { names: "theme" })]);
    const bare = { ...graph, boxes: graph.boxes.map((box) => ({ ...box, inputs: [], exits: [] })) };
    await render({ graph: bare });
    expect(container.querySelector(".autopic__io")).toBeNull();
  });

  it("says none of it on an automation's picture, whose second line is the library, and keeps its boxes a line shorter", async () => {
    await render({ graph: action() });
    const tall = parseFloat(nodes()[0]!.style.height);
    const { boundary: _, ...graph } = action();
    await render({ graph });
    expect(container.querySelector(".autopic__io")).toBeNull();
    expect(parseFloat(nodes()[0]!.style.height)).toBeLessThan(tall);
  });
});

describe("what the picture marks, as the mock draws it", () => {
  /** Take a task, then check it, which either sends it back to be fixed or on to be shipped. */
  const branching = () =>
    detail({
      placements: [
        step({ id: 1, name: "take", global: true }),
        step({
          id: 2,
          name: "check",
          exits: [
            { id: 21, name: "fix it", outputs: [] },
            { id: 22, name: "ship it", outputs: [] },
            { id: 23, name: "*", outputs: [] },
          ],
        }),
        step({ id: 3, name: "fix", exits: [{ id: 30, name: "完了", outputs: [] }] }),
        step({ id: 4, name: "ship", exits: [{ id: 40, name: "完了", outputs: [] }] }),
      ],
      edges: [
        { id: 1, fromId: 1, exitName: "完了", toId: 2, ends: "go" },
        { id: 2, fromId: 2, exitName: "fix it", toId: 3, ends: "go" },
        { id: 3, fromId: 2, exitName: "ship it", toId: 4, ends: "go" },
        { id: 4, fromId: 2, exitName: "*", ends: "halt" },
      ],
    });
  it("numbers each box, marks the one that takes the task, and says which library it comes from", async () => {
    await render({ graph: branching() });
    expect(nodes().map((one) => one.querySelector(".autopic__no")?.textContent)).toEqual(["1", "2", "3", "4"]);
    // Over the box that takes the task, and over no other.
    const takes = [...container.querySelectorAll<HTMLElement>(".autopic__takes")];
    expect(takes.map((one) => one.textContent)).toEqual([t("auto.step.takesTask")]);
    expect(takes[0]!.style.top).toBe(nodes()[0]!.style.top);
    // It ends short of the box's right edge, where a line in from the right margin lands.
    const [box, px] = [nodes()[0]!, (css: string) => parseFloat(css)];
    expect(px(takes[0]!.style.left)).toBe(px(box.style.left) + px(box.style.width) - TAKES_INSET);
    expect(nodes()[0]!.querySelector(".autopic__lib")?.textContent).toBe(t("auto.actions.reachGlobal"));
    expect(nodes()[1]!.querySelector(".autopic__lib")?.textContent).toBe(t("auto.actions.reachProject"));
  });

  it("colours a line by what it is, ends it in an arrow, and says what the colours mean", async () => {
    await render({ graph: branching() });
    const drawn = [...container.querySelectorAll<SVGPolylineElement>("polyline.autopic__line")].map((one) => ({
      cls: one.getAttribute("class") ?? "",
      head: one.getAttribute("marker-end"),
    }));
    // In the order the layout lists them: the edges in the order they were made.
    expect(drawn[0]!.cls).toContain("autopic__line--next");
    expect(drawn[1]!.cls).toContain("autopic__line--branch");
    expect(drawn[2]!.cls).toContain("autopic__line--branch");
    expect(drawn[3]!.cls).toContain("autopic__line--error");
    // Into a box it ends in a head; one that stops the run ends in its words instead.
    expect(drawn[0]!.head).toMatch(/^url\(#.*-next\)$/);
    expect(drawn[3]!.head).toBeNull();
    const legend = container.querySelector(".autopic__legend")!;
    for (const key of [
      "auto.pic.legendNext",
      "auto.pic.legendBack",
      "auto.pic.legendBranch",
      "auto.pic.lap",
      "auto.pic.entry",
      "auto.pic.legendUnfed",
      "auto.pic.legendOpen",
    ]) {
      expect(legend.textContent).toContain(t(key));
    }
    // Only an action's picture has lines leaving it by one of its ways out.
    expect(legend.textContent).not.toContain(t("auto.pic.legendLeaves"));
  });
});

describe("a way out nothing has been decided for (AMB-D-1003)", () => {
  const lone = () => detail({ placements: [step({ id: 1, name: "write" })] });
  const presses = () => [...container.querySelectorAll<HTMLButtonElement>(".autopic__open")];

  it("hangs dashed and ends in a press shown without being pointed at, which puts the next box on it", async () => {
    const onOpenExit = vi.fn();
    await render({ graph: lone(), onOpenExit });
    expect(container.querySelectorAll("polyline.autopic__line--open")).toHaveLength(1);
    expect(presses().map((one) => one.textContent)).toEqual([t("auto.pic.openPut")]);
    expect(presses()[0]!.disabled).toBe(false);
    await act(async () => presses()[0]!.click());
    expect(onOpenExit).toHaveBeenCalledWith({ boxId: 1, exitName: "完了" });
  });

  it("holds the press shut where nothing can be put in", async () => {
    await render({ graph: lone() });
    expect(presses()[0]!.disabled).toBe(true);
  });
});

describe("one role's round, as the build screen draws it", () => {
  const done = (id: number) => [{ id, name: "完了", outputs: [] }];
  function rounds(over: Partial<AutomationDetailDto> = {}): AutomationDetailDto {
    return {
      id: 7,
      projectId: 1,
      name: "Morning round",
      notes: "",
      archived: false,
      triggers: [],
      roles: [
        { id: 10, name: "Research", headcount: 1, startsBy: "task", entryPlacementId: 1, passes: [] },
        { id: 20, name: "Design", headcount: 1, startsBy: "task", entryPlacementId: 2, passes: [] },
        { id: 30, name: "Build", headcount: 1, startsBy: "task", entryPlacementId: 4, passes: [] },
        { id: 40, name: "Upkeep", headcount: 1, startsBy: "task", passes: [] },
      ],
      placements: [
        step({
          id: 1,
          name: "調べる",
          roleId: 10,
          exits: [{ id: 10, name: "完了", outputs: [{ name: "notes", kind: "value", required: true }] }],
        }),
        step({
          id: 2,
          name: "書く",
          roleId: 20,
          inputs: [{ name: "notes", kind: "value", required: true }],
          exits: [{ id: 20, name: "完了", outputs: [{ name: "design", kind: "value", required: true }] }],
          steps: [
            {
              stepId: 1,
              name: "案を考える",
              interactive: false,
              script: false,
              builtin: false,
              cleanRoom: false,
              carrier: { agent: "claude-code", model: "opus", chosenAt: { kind: "role", roleId: 20 }, agentByStep: false, modelByStep: false },
            },
            {
              stepId: 2,
              name: "設計を書く",
              interactive: false,
              script: false,
              builtin: false,
              cleanRoom: false,
              carrier: { agent: "claude-code", model: "haiku", chosenAt: { kind: "step" }, agentByStep: false, modelByStep: true },
            },
            { stepId: 3, name: "整える", interactive: false, script: true, builtin: false, cleanRoom: false },
          ],
        }),
        step({
          id: 3,
          name: "確かめる",
          roleId: 20,
          exits: [...done(30), { id: 31, name: "again", outputs: [] }],
        }),
        step({ id: 4, name: "実装", roleId: 30, exits: done(40) }),
      ],
      edges: [
        { id: 1, fromId: 1, exitName: "完了", ends: "go", toId: 2 },
        { id: 2, fromId: 2, exitName: "完了", ends: "go", toId: 3 },
        { id: 3, fromId: 3, exitName: "again", ends: "go", toId: 2 },
        { id: 4, fromId: 3, exitName: "完了", ends: "go", toId: 4 },
      ],
      wires: [{ id: 1, fromId: 1, fromExitName: "完了", fromPortName: "notes", toId: 2, toPortName: "notes" }],
      maxHeadcount: 10,
      maxRunLimit: 100,
      failureValues: [],
      heldBy: [],
      unsaved: false,
      saveBlocks: [],
      ...over,
    };
  }

  const sources = () => [...container.querySelectorAll(".autopic__source")].map((one) => one.textContent);
  const ends = () => [...container.querySelectorAll(".autopic__end")].map((one) => one.textContent);
  const row = () => [...container.querySelector(".autopic__flow")!.children].map((one) => one.getAttribute("class"));

  it("says in one row where its waiting tasks come from, the waiting tasks, the actions, and whom it hands on to", async () => {
    await render({ graph: automationGraph(rounds(), 20) });
    expect(sources()).toEqual([tf("auto.pic.fromRole", { role: "Research" })]);
    expect(container.querySelector(".autopic__desk")!.textContent).toBe(t("auto.pic.waiting"));
    expect(ends()).toEqual([t("auto.pic.handsOn") + "Build"]);
    // Sources, then the waiting tasks, then the picture, then hands on, from left to right with an
    // arrow between each, in one frame; the legend and the note on who decides stay under it.
    expect(row()).toEqual([
      "autopic__sources",
      "autopic__flowarrow",
      "autopic__desk",
      "autopic__flowarrow",
      "autopic",
      "autopic__flowarrow",
      "autopic__end autopic__end--pass",
    ]);
    const flow = container.querySelector(".autopic__flow")!;
    expect(flow.nextElementSibling?.className).toBe("autopic__legend");
    expect(flow.nextElementSibling?.nextElementSibling?.textContent).toBe(t("auto.pic.roundNote"));
    expect(nodes().map((one) => one.querySelector(".autopic__nodename")!.textContent)).toEqual(["書く", "確かめる"]);
  });

  it("says a person files the role's tasks where nothing else does, and ends at the last action where it hands on to nobody", async () => {
    await render({ graph: automationGraph(rounds({ edges: [] }), 10) });
    expect(sources()).toEqual([tf("auto.pic.byPeople", { role: "Research" })]);
    expect(ends()).toEqual([]);
    expect(row()).toEqual(["autopic__sources", "autopic__flowarrow", "autopic__desk", "autopic__flowarrow", "autopic"]);
  });

  /** Design's round, filing a task for Build that depends on another and one for Upkeep. */
  function filing(): AutomationDetailDto {
    const base = rounds();
    return {
      ...base,
      roles: base.roles.map((one) =>
        one.id === 20
          ? {
              ...one,
              passes: [
                { toRole: 30, placement: 3, name: "起票する", depends: true, taskRef: "T-9", taskTitle: "テストを足す" },
                { toRole: 40, placement: 3, name: "直しを起票する", depends: false },
              ],
            }
          : one,
      ),
    };
  }

  it("draws a filing frame for each role it files a task for, with the role's icon and name and the task's title", async () => {
    await render({ graph: automationGraph(filing(), 20) });
    expect(ends()).toEqual([
      t("auto.pic.files") +
        tf("auto.pic.passRole", { role: "Build" }) +
        tf("auto.pic.passTitle", { title: "テストを足す" }) +
        t("auto.pic.dependsWait"),
      t("auto.pic.files") + tf("auto.pic.passRole", { role: "Upkeep" }) + tf("auto.pic.passTitle", { title: "直しを起票する" }),
    ]);
    // Each frame carries the role's icon beside its name, outside the words.
    const roles = [...container.querySelectorAll(".autopic__endrole")];
    expect(roles.map((one) => one.querySelectorAll(".identicon").length)).toEqual([1, 1]);
    // No arrow from the picture into the frames it files for: a dotted line into each, from the box
    // that files it.
    expect(row()).toEqual([
      "autopic__sources",
      "autopic__flowarrow",
      "autopic__desk",
      "autopic__flowarrow",
      "autopic",
      "autopic__end autopic__end--pass autopic__end--files",
      "autopic__end autopic__end--pass autopic__end--files",
      "autopic__filings",
    ]);
    expect(container.querySelectorAll(".autopic__filings .autopic__filing")).toHaveLength(2);
    expect(container.querySelector(".autopic__node[data-box='3']")).not.toBeNull();
  });

  it("puts a line out to another role's box before the frames it files for, with an arrow into it", async () => {
    // Design files a task for Upkeep alone, and its line out to Build's box files none.
    const base = filing();
    const onlyUpkeep = {
      ...base,
      roles: base.roles.map((one) => (one.id === 20 ? { ...one, passes: one.passes.filter((pass) => pass.toRole === 40) } : one)),
    };
    await render({ graph: automationGraph(onlyUpkeep, 20) });
    expect(row()).toEqual([
      "autopic__sources",
      "autopic__flowarrow",
      "autopic__desk",
      "autopic__flowarrow",
      "autopic",
      "autopic__flowarrow",
      "autopic__end autopic__end--pass",
      "autopic__end autopic__end--pass autopic__end--files",
      "autopic__filings",
    ]);
    expect(container.querySelectorAll(".autopic__filings .autopic__filing")).toHaveLength(1);
  });

  it("says each task another role files for this one among where its waiting tasks come from", async () => {
    await render({ graph: automationGraph(filing(), 30) });
    // Design's line into this round is not said again: its filing already names Design.
    expect(sources()).toEqual([
      tf("auto.pic.filedBy", { role: "Design" }) + tf("auto.pic.passTitle", { title: "テストを足す" }) + t("auto.pic.dependsWait"),
    ]);
    expect(container.querySelectorAll(".autopic__source--files")).toHaveLength(1);
  });

  it("says a failed round's incident first, then each trigger with when it files, then the roles", async () => {
    const trigger: AutomationTriggerDto = {
      id: 1,
      enabled: true,
      name: "Daily check",
      roleId: 20,
      when: { kind: "every", minutes: 60 },
      task: { kind: "fixed", title: "Check", notes: "" },
      values: [],
      nextAt: "2026-11-07T00:00:00Z",
    };
    const automation = rounds({ failuresTo: { kind: "role", roleId: 20 }, triggers: [trigger] });
    await render({ graph: automationGraph(automation, 20) });
    expect(sources()).toEqual([
      t("auto.pic.fromFailures"),
      t("auto.pic.byTrigger") + whenLine(trigger, automation.roles),
      tf("auto.pic.fromRole", { role: "Research" }),
    ]);
    // The trigger's name is read on hover.
    expect(container.querySelectorAll(".autopic__source")[1]!.getAttribute("title")).toBe("Daily check");
  });

  it("writes the steps inside the action, what it takes in and hands on, and the loop back into it", async () => {
    await render({ graph: automationGraph(rounds(), 20) });
    const write = nodes()[0]!;
    expect(write.querySelector(".autopic__actionword")!.textContent).toBe(t("auto.pic.actionWord"));
    // One card a step, the badge of who carries it out before its name, an AI's step's kind under
    // them, an arrow between two. A script's badge says all there is, and its card has no kind.
    const cards = [...write.querySelectorAll(".autopic__step")];
    expect(cards.map((one) => [
      one.querySelector(".autopic__stepname > .stepbadge")!.className,
      one.querySelector(".autopic__stepword")!.textContent,
      one.querySelector(".autopic__stepkind")?.textContent ?? null,
    ])).toEqual([
      ["stepbadge stepbadge--ai", "案を考える", t("auto.pic.stepRole")],
      ["stepbadge stepbadge--ai", "設計を書く", tf("auto.pic.stepOwn", { what: tf("auto.pic.stepOwnModel", { name: "haiku" }) })],
      ["stepbadge stepbadge--script", "整える", null],
    ]);
    expect(cards.map((one) => one.className)).toEqual([
      "autopic__step autopic__step--role",
      "autopic__step autopic__step--own",
      "autopic__step autopic__step--script",
    ]);
    expect(write.querySelectorAll(".autopic__steparrow").length).toBe(2);
    // The name is set as one label with "Action ·", and each card as wide as the layout measured it.
    expect(write.querySelector(".autopic__nodename")!.className).toBe("autopic__nodename autopic__nodename--action");
    expect(cards.every((one) => /^\d+px$/.test((one as HTMLElement).style.width))).toBe(true);
    // The input is fed from Research's box, numbered as the whole automation numbers it.
    expect(write.textContent).toContain(tf("auto.pic.ioIn", { names: tf("auto.pic.ioFrom", { name: "notes", no: 1 }) }));
    expect(write.textContent).toContain(tf("auto.pic.ioOut", { names: "design" }));
    expect(write.querySelector(".autopic__loop")!.textContent).toBe(tf("auto.pic.loopBack", { no: 3, exit: "again" }));
    expect(nodes()[1]!.querySelector(".autopic__loop")).toBeNull();
    // No line goes back up the margin, and the legend says the loop in its place.
    expect(container.querySelector(".autopic__line--back")).toBeNull();
    expect(container.querySelector(".autopic__swatch--back")).toBeNull();
    expect(container.querySelector(".autopic__legend")!.textContent).toContain(t("auto.pic.legendLoop"));
  });

  it("keeps the presses: a box opens its panel, and a line out of the round takes a box", async () => {
    const onPickBox = vi.fn();
    const onInsert = vi.fn();
    await render({ graph: automationGraph(rounds(), 20), onPickBox, onInsert });
    await act(async () => {
      nodes()[1]!.click();
    });
    expect(onPickBox).toHaveBeenCalledWith(3);
    expect(plusses().length).toBeGreaterThan(0);
  });

  it("draws a box no round reaches, which opens its panel, and says nothing of it among where tasks come from", async () => {
    // A line moved off the tidying box leaves it on no round, its own line still going on into Design's box.
    const stray = rounds({
      placements: [...rounds().placements, step({ id: 5, name: "片付ける", exits: done(50) })],
      edges: [...rounds().edges, { id: 5, fromId: 5, exitName: "完了", ends: "go", toId: 3 }],
    });
    const onPickBox = vi.fn();
    for (const roleId of [10, 20, 30, 40]) {
      await render({ graph: automationGraph(stray, roleId), onPickBox });
      expect(container.querySelector(".autopic__node[data-box='5']")).not.toBeNull();
    }
    await render({ graph: automationGraph(stray, 20), onPickBox });
    expect(sources()).toEqual([tf("auto.pic.fromRole", { role: "Research" })]);
    await act(async () => {
      container.querySelector<HTMLButtonElement>(".autopic__node[data-box='5']")!.click();
    });
    expect(onPickBox).toHaveBeenCalledWith(5);
  });

  it("marks no box as where a run opens, and lists a filing in the legend in its place", async () => {
    await render({ graph: automationGraph(rounds(), 20) });
    expect(container.querySelector(".autopic__entry")).toBeNull();
    const legend = container.querySelector(".autopic__legend")!;
    expect(legend.textContent).not.toContain(t("auto.pic.entry"));
    expect(legend.querySelector(".autopic__swatch--files")).not.toBeNull();
    expect(legend.textContent).toContain(t("auto.pic.legendFiles"));
  });

  it("draws the waiting tasks with no line on from them, and says so in words, where the role's round reaches nothing", async () => {
    await render({ graph: automationGraph(rounds(), 40) });
    expect(nodes()).toHaveLength(0);
    expect(row()).toEqual(["autopic__sources", "autopic__flowarrow", "autopic__desk", "autopic__roundempty"]);
    expect(container.querySelector(".autopic__roundempty")!.textContent).toBe(t("auto.pic.roundEmpty"));
    expect(container.querySelector(".autopic__legend")).toBeNull();
  });

  it("draws where a role's round starts from, with no words, where nothing is on the automation", async () => {
    await render({ graph: automationGraph(rounds({ placements: [], edges: [], wires: [] }), 40) });
    expect(row()).toEqual(["autopic__sources", "autopic__flowarrow", "autopic__desk"]);
    expect(sources()).toEqual([tf("auto.pic.byPeople", { role: "Upkeep" })]);
    expect(container.querySelector(".autopic__roundempty")).toBeNull();
  });

  /** Upkeep, made to start by a trigger, with the triggers named aimed at it. */
  function byTrigger(triggers: AutomationTriggerDto[], over: Partial<AutomationDetailDto> = {}): AutomationDetailDto {
    const base = rounds(over);
    return {
      ...base,
      triggers,
      roles: base.roles.map((one) => (one.id === 40 ? { ...one, startsBy: "trigger" as const } : one)),
    };
  }

  const daily: AutomationTriggerDto = {
    id: 2,
    enabled: true,
    name: "毎朝の在庫確認",
    roleId: 40,
    when: { kind: "every", minutes: 1440 },
    task: { kind: "fixed", title: "", notes: "" },
    values: [],
    nextAt: "2026-11-07T00:00:00Z",
  };

  it("draws a role started by a trigger from its triggers, into a dashed box that files no task", async () => {
    const automation = byTrigger([daily], { placements: [], edges: [], wires: [] });
    await render({ graph: automationGraph(automation, 40) });
    expect(row()).toEqual(["autopic__sources", "autopic__flowarrow", "autopic__desk autopic__desk--trigger"]);
    expect(sources()).toEqual([t("auto.pic.byTrigger") + whenLine(daily, automation.roles)]);
    const desk = container.querySelector(".autopic__desk")!;
    expect(desk.textContent).toBe(t("auto.build.roleStartsTrigger") + t("auto.pic.filesNoTask"));
    expect(desk.textContent).not.toContain(t("auto.pic.waiting"));
  });

  it("says no person files for a role started by a trigger, and draws its box alone where no trigger is aimed at it", async () => {
    await render({ graph: automationGraph(byTrigger([]), 40) });
    expect(container.querySelector(".autopic__sources")).toBeNull();
    expect(row()).toEqual(["autopic__desk autopic__desk--trigger", "autopic__roundempty"]);
  });

  it("draws a role started by a task as it was: its waiting tasks", async () => {
    await render({ graph: automationGraph(byTrigger([daily]), 20) });
    expect(container.querySelector(".autopic__desk")!.className).toBe("autopic__desk");
    expect(container.querySelector(".autopic__desk")!.textContent).toBe(t("auto.pic.waiting"));
  });

  it("tells the screen how wide its row has to be, and that a picture with no row needs nothing", async () => {
    const onRowNeeds = vi.fn();
    await render({ graph: automationGraph(rounds(), 20), onRowNeeds });
    expect(onRowNeeds).toHaveBeenCalledTimes(1);
    expect(onRowNeeds).toHaveBeenLastCalledWith(expect.any(Number));
    await render({ graph: null, onRowNeeds });
    expect(onRowNeeds).toHaveBeenLastCalledWith(0);
  });

  it("counts each frame it hands on to in how wide its row has to be, at its own whole width", async () => {
    // Every heading of a source 40px wide, every frame handed on to 120px, and nothing else with a width
    // of its own: the sources give way down to their heading, a frame handed on to does not.
    // Design's round hands on to Build in one frame; filing for Build and Upkeep, it hands on in two.
    const width = vi
      .spyOn(HTMLElement.prototype, "offsetWidth", "get")
      .mockImplementation(function (this: HTMLElement) {
        if (this.classList.contains("autopic__sourcehead")) return 40;
        return this.classList.contains("autopic__end--pass") ? 120 : 0;
      });
    try {
      const onRowNeeds = vi.fn();
      await render({ graph: automationGraph(rounds(), 20), onRowNeeds });
      const one = onRowNeeds.mock.lastCall![0] as number;
      await render({ graph: automationGraph(filing(), 20), onRowNeeds });
      expect(onRowNeeds.mock.lastCall![0]).toBe(one + 120);
    } finally {
      width.mockRestore();
    }
  });
});
