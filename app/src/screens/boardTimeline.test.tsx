// @vitest-environment jsdom
// The board's timeline reads one page of the dated tasks, soonest due first, never the project whole. What these
// guard is the question sent to core — the page, the filters and the words searched for written into every read — and
// the axis, which has to be the same on every page.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { PAGE_SIZE } from "../components/Pager";
import { addDays } from "../core/calendar";
import { statusLabel, t, tf } from "../core/i18n";
import { tasks as fixtures } from "../mock/data";
import type { TaskCard } from "../mock/types";

type SpanArgs = { projectId: number | null; filter: string; text: string | null; pin: number | null };
type PageArgs = SpanArgs & { sort: string; limit: number | null; offset: number; pinInOrder: boolean };

const hoisted = vi.hoisted(() => ({
  /** Every page asked of core, in order. */
  asked: [] as PageArgs[],
  /** Every span of due days asked of core, in order. */
  spans: [] as SpanArgs[],
  /** The tasks the words match, whatever they are. */
  found: [] as number[],
  /** Whether core refuses every read with words in it. */
  refuse: false,
  /** The project's tasks, soonest due first. */
  tasks: [] as TaskCard[],
  /** While set, no page of rows is answered until it resolves; the counts and the span still are. */
  gate: null as Promise<void> | null,
  /** While set, no span is answered until it resolves. */
  spanGate: null as Promise<void> | null,
}));

vi.mock("../core/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../core/ipc")>()),
  invoke: async (cmd: string, args: Record<string, unknown>) => {
    if (cmd === "project_bound_folders") {
      return [{ id: 1, path: "/repo", exists: true, mismatch: null, legacy: false, pointerMissing: false, foreign: null }];
    }
    const day = (tk: TaskCard) => (tk.due?.kind === "day" ? tk.due.day : null);
    const matching = (q: SpanArgs) => {
      const status = /status:(\S+)/.exec(q.filter)?.[1].split(",");
      return hoisted.tasks
        .filter((tk) => !status || status.includes(tk.status))
        .filter((tk) => !q.filter.includes("due:any") || day(tk) !== null)
        .filter((tk) => !q.filter.includes("due:none") || day(tk) === null)
        .filter((tk) => q.text === null || hoisted.found.includes(tk.id) || tk.id === q.pin);
    };
    if (cmd === "task_due_span") {
      const q = args as SpanArgs;
      hoisted.spans.push(q);
      if (hoisted.spanGate) await hoisted.spanGate;
      const days = matching(q).flatMap((tk) => day(tk) ?? []).sort();
      return days.length > 0 ? { first: days[0], last: days[days.length - 1] } : null;
    }
    if (cmd !== "task_page") return [];
    const q = args as PageArgs;
    hoisted.asked.push(q);
    if (hoisted.refuse && q.text !== null) throw new Error("core refused");
    if (hoisted.gate && q.limit !== 0) await hoisted.gate;
    const matched = matching(q);
    if (!q.pinInOrder) matched.sort((a, b) => Number(b.id === q.pin) - Number(a.id === q.pin));
    const end = q.limit === null ? undefined : q.offset + q.limit;
    return { tasks: matched.slice(q.offset, end), totalMatched: matched.length, offset: q.offset, limit: q.limit, dependencies: [] };
  },
}));

// The screens are inside Tauri, so their reads go to the core above; the project opens on the timeline.
vi.mock("../core/snapshot", async (importOriginal) => {
  const orig = await importOriginal<typeof import("../core/snapshot")>();
  let from: unknown;
  let onTimeline: ReturnType<typeof orig.getSnapshot>;
  return {
    ...orig,
    inTauri: () => true,
    getSnapshot: () => {
      const snap = orig.getSnapshot();
      if (snap !== from) {
        from = snap;
        onTimeline = { ...snap, projects: snap.projects.map((p) => ({ ...p, view: "timeline" as const })) };
      }
      return onTimeline;
    },
  };
});

// Drawn for the moment before the project's count comes back, and no part of the timeline.
vi.mock("../components/FirstLoop", () => ({ FirstLoop: () => null }));

import { BoardScreen } from "./BoardScreen";
import { StoreProvider } from "../store/store";
import { loadSnapshot } from "../core/snapshot";
import { __queryCache, invalidateScopes } from "../core/query";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const TODAY = "2026-07-15";
/** The dated tasks: one full page and a part of a second. */
const DATED = PAGE_SIZE + 10;
const FIRST = "2026-07-05";
const LAST = addDays(FIRST, DATED - 1);
/** How many undated tasks the bucket lays out. */
const CAP = 24;
const UNDATED = CAP + 6;

let container: HTMLDivElement;
/** The shell's header row, where the screen puts its toolbar. */
let header: HTMLDivElement;
let root: Root;

/** Let the reads land, and the reads their answers set off. */
async function settle() {
  for (let round = 0; round < 5; round++) {
    await act(async () => { await new Promise((r) => setTimeout(r, 0)); });
  }
}

async function open() {
  act(() => root.render(createElement(
    StoreProvider, null,
    createElement(BoardScreen, {
      projectId: 1, headerSlot: header, selectedTaskId: null, onSelectTask: () => {}, selectedDecisionId: null,
      onSelectDecision: () => {}, onComposeTask: () => {}, onOpenSettings: () => {}, onStartTerminal: () => {},
      onOpenAutomations: () => {},
    }),
  )));
  await settle();
}

const titles = () => [...container.querySelectorAll(".tl__title")].map((e) => e.textContent);
const undated = () => [...container.querySelectorAll(".cal__nodue .cal__chip")].map((e) => e.getAttribute("title"));
/** The two ends of the axis, and where today falls on it. */
const axis = () => [
  ...[...container.querySelectorAll(".tl__ruler-date")].map((e) => e.textContent),
  container.querySelector<HTMLElement>(".tl__todayline")?.style.left,
];
const pagerInfo = () => container.querySelector(".pager__info")?.textContent;
const range = (from: number, to: number, total = DATED) => tf("pager.range", { from, to, total });
/** The reads that carry rows; a `limit: 0` read is a count. */
const rowsAsked = () => hoisted.asked.filter((q) => q.limit !== 0);
const datedAsked = () => rowsAsked().filter((q) => q.filter.startsWith("due:any"));

const click = (el: Element | null | undefined) => {
  if (!el) throw new Error("nothing to press");
  act(() => { (el as HTMLElement).click(); });
};
const next = () => click(container.querySelector('[aria-label="next"]'));

function type(text: string) {
  const box = container.querySelector<HTMLInputElement>(".board__search")!;
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(box, text);
    box.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

const card = (id: number, title: string, day: string | null): TaskCard => ({
  ...fixtures[0], id, title, projectId: 1, status: "todo", due: day === null ? null : { kind: "day", day },
});

beforeAll(async () => {
  await loadSnapshot();
});

beforeEach(() => {
  // Only the clock is held: the reads still settle on real timers.
  vi.useFakeTimers({ toFake: ["Date"], now: new Date(2026, 6, 15, 12) });
  // The cache outlives a mount, and a page another test read would be painted without being asked for.
  (__queryCache as unknown as Map<string, unknown>).clear();
  hoisted.asked = [];
  hoisted.spans = [];
  hoisted.found = [];
  hoisted.refuse = false;
  hoisted.gate = null;
  hoisted.spanGate = null;
  hoisted.tasks = [
    ...[...Array(DATED)].map((_, n) => card(1001 + n, `D${n + 1}`, addDays(FIRST, n))),
    ...[...Array(UNDATED)].map((_, n) => card(2001 + n, `U${n + 1}`, null)),
  ];
  container = document.createElement("div");
  header = document.createElement("div");
  document.body.append(header, container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  header.remove();
  vi.useRealTimers();
});

describe("the board's timeline view", () => {
  it("reads one page of the dated, soonest first, and the head of the undated, never the project whole", async () => {
    await open();

    expect(rowsAsked().map((q) => [q.filter, q.sort, q.limit, q.offset])).toEqual([
      ["due:any", "due", PAGE_SIZE, 0],
      ["due:none", "order", CAP, 0],
    ]);
    expect(titles().length).toBe(PAGE_SIZE);
    expect(titles()[0]).toBe("D1");
    expect(pagerInfo()).toContain(range(1, PAGE_SIZE));
  });

  it("draws every page on the one axis, the first and the last due day of them all", async () => {
    await open();
    const first = axis();
    expect(first.slice(0, 2)).toEqual([addDays(FIRST, -1), addDays(LAST, 1)]);

    next();
    await settle();
    expect(titles()).toEqual([...Array(DATED - PAGE_SIZE)].map((_, n) => `D${PAGE_SIZE + n + 1}`));
    expect(axis()).toEqual(first);
    expect(hoisted.spans.length).toBe(1);
  });

  it("puts today on the axis when every task is due after it", async () => {
    hoisted.tasks = [card(1001, "later", "2026-08-01")];
    await open();

    expect(axis().slice(0, 2)).toEqual([addDays(TODAY, -1), "2026-08-02"]);
  });

  it("draws no pager when the dated fit on one page, however many are undated", async () => {
    hoisted.tasks = hoisted.tasks.filter((tk) => !tk.due || tk.id <= 1000 + PAGE_SIZE);
    await open();

    expect(titles().length).toBe(PAGE_SIZE);
    expect(container.querySelector(".pager")).toBeNull();
  });

  it("counts the undated it did not read", async () => {
    await open();

    expect(undated().length).toBe(CAP);
    expect(container.querySelector(".cal__nodue-label")?.textContent).toBe(tf("cal.noDue", { n: UNDATED }));
    expect(container.querySelector(".cal__nodue .cal__more")?.textContent).toBe(tf("cal.more", { n: UNDATED - CAP }));
  });

  it("draws the undated alone, with no axis, when no task has a due", async () => {
    hoisted.tasks = [card(2001, "U1", null)];
    await open();
    expect(undated()).toEqual(["U1"]);
    expect(container.querySelector(".tl__axis")).toBeNull();
    expect(container.textContent).not.toContain(t("cal.empty"));
  });

  it("keeps the rows and the pager up until the next page arrives", async () => {
    await open();
    let answer = () => {};
    hoisted.gate = new Promise<void>((r) => { answer = () => r(); });

    next();
    await settle();
    expect(titles()[0]).toBe("D1");
    expect(pagerInfo()).toBeDefined();

    answer();
    await settle();
    expect(titles()[0]).toBe(`D${PAGE_SIZE + 1}`);
  });

  it("draws no row before the axis is known", async () => {
    let answer = () => {};
    hoisted.spanGate = new Promise<void>((r) => { answer = () => r(); });
    await open();
    expect(titles()).toEqual([]);

    answer();
    await settle();
    expect(titles().length).toBe(PAGE_SIZE);
  });

  it("asks core for the filters in every read, from the first page", async () => {
    hoisted.tasks[0] = { ...hoisted.tasks[0], status: "done" };
    await open();
    next();
    await settle();
    hoisted.asked = [];
    hoisted.spans = [];

    click(header.querySelector(".filtertoggle"));
    click([...container.querySelectorAll(".filterpanel .filterchip")].find((b) => b.textContent === statusLabel("todo")));
    await settle();

    expect(rowsAsked().map((q) => [q.filter, q.offset])).toEqual([["due:any status:todo", 0], ["due:none status:todo", 0]]);
    expect(hoisted.spans.map((q) => q.filter)).toEqual(["due:any status:todo"]);
    expect(titles()[0]).toBe("D2");
    expect(axis()[0]).toBe(FIRST);
  });

  it("hands core the words searched for, and draws what they match, nothing included", async () => {
    await open();
    hoisted.found = [1003, 1007, 2002];
    type("配色");
    await settle();
    expect(datedAsked().slice(-1)[0]).toMatchObject({ text: "配色", pin: null, offset: 0 });
    expect(titles()).toEqual(["D3", "D7"]);
    expect(undated()).toEqual(["U2"]);

    hoisted.found = [];
    type("見つからない語");
    await settle();
    expect(titles()).toEqual([]);
    expect(container.textContent).toContain(t("cal.empty"));
    expect(container.textContent).not.toContain(t("board.searchFailed"));
  });

  it("says a search could not run, and not that it found nothing", async () => {
    await open();
    hoisted.refuse = true;
    type("配色");
    await settle();
    expect(container.textContent).toContain(t("board.searchFailed"));
    expect(titles()).toEqual([]);
    expect(container.textContent).not.toContain(t("cal.empty"));

    type("");
    await settle();
    expect(container.textContent).not.toContain(t("board.searchFailed"));
    expect(titles().length).toBe(PAGE_SIZE);
  });

  it("keeps the task a number names in due order among what the words found", async () => {
    await open();
    hoisted.found = [1003];
    type("1007");
    await settle();

    expect(datedAsked().slice(-1)[0]).toMatchObject({ text: "1007", pin: 1007, pinInOrder: true });
    expect(hoisted.spans.slice(-1)[0]).toMatchObject({ text: "1007", pin: 1007 });
    expect(titles()).toEqual(["D3", "D7"]);
  });

  it("reads the axis again when a task moves", async () => {
    await open();
    hoisted.tasks[DATED - 1] = card(1000 + DATED, "moved", addDays(LAST, 30));
    act(() => invalidateScopes(new Set(["tasks"])));
    await settle();

    expect(axis()[1]).toBe(addDays(LAST, 31));
  });
});
