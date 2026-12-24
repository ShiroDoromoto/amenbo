// @vitest-environment jsdom
// The board's calendar reads the month it shows and the head of the undated, never the project whole. What
// these guard is the question sent to core — the days on the grid, the filters and the words searched for handed
// to both reads — and what a day and the bucket under the grid say of the tasks that were not read.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { statusLabel, t, tf } from "../core/i18n";
import { tasks as fixtures } from "../mock/data";
import type { TaskCard } from "../mock/types";

type PageArgs = {
  projectId: number | null; filter: string; sort: string; limit: number | null; offset: number;
  text: string | null; pin: number | null;
};

type DaysArgs = {
  projectId: number | null; filter: string; from: string; to: string; text: string | null; pin: number | null;
};

const hoisted = vi.hoisted(() => ({
  /** Every grid of days asked of core, in order. */
  askedDays: [] as DaysArgs[],
  /** Every page asked of core, in order. */
  asked: [] as PageArgs[],
  /** The tasks the words match, whatever they are. */
  found: [] as number[],
  /** Whether core refuses every read with words in it. */
  refuse: false,
  /** The project's tasks, in list order. */
  tasks: [] as TaskCard[],
  /** While set, no page of rows is answered until it resolves; the counts still are. */
  gate: null as Promise<void> | null,
}));

vi.mock("../core/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../core/ipc")>()),
  invoke: async (cmd: string, args: Record<string, unknown>) => {
    if (cmd === "project_bound_folders") {
      return [{ id: 1, path: "/repo", exists: true, mismatch: null, legacy: false, pointerMissing: false, foreign: null }];
    }
    const day = (tk: TaskCard) => (tk.due?.kind === "day" ? tk.due.day : null);
    const matching = (q: PageArgs | DaysArgs) => {
      const status = /status:(\S+)/.exec(q.filter)?.[1].split(",");
      const undated = /due:none/.test(q.filter);
      return hoisted.tasks
        .filter((tk) => !status || status.includes(tk.status))
        .filter((tk) => !undated || day(tk) === null)
        .filter((tk) => q.text === null || hoisted.found.includes(tk.id) || tk.id === q.pin);
    };
    if (cmd === "task_due_days") {
      const q = args as DaysArgs;
      hoisted.askedDays.push(q);
      if (hoisted.refuse && q.text !== null) throw new Error("core refused");
      if (hoisted.gate) await hoisted.gate;
      const matched = matching(q);
      const days = [...new Set(matched.map(day))].filter((d): d is string => d !== null && q.from <= d && d <= q.to);
      return days.sort().map((d) => {
        const due = matched.filter((tk) => day(tk) === d);
        return { day: d, total: due.length, first: due.slice(0, 3) };
      });
    }
    if (cmd !== "task_page") return [];
    const q = args as PageArgs;
    hoisted.asked.push(q);
    if (hoisted.gate && q.limit !== 0) await hoisted.gate;
    const matched = matching(q);
    const end = q.limit === null ? undefined : q.offset + q.limit;
    return { tasks: matched.slice(q.offset, end), totalMatched: matched.length, offset: q.offset, limit: q.limit, dependencies: [] };
  },
}));

// The screens are inside Tauri, so their reads go to the core above; the project opens on the calendar.
vi.mock("../core/snapshot", async (importOriginal) => {
  const orig = await importOriginal<typeof import("../core/snapshot")>();
  let from: unknown;
  let onCalendar: ReturnType<typeof orig.getSnapshot>;
  return {
    ...orig,
    inTauri: () => true,
    getSnapshot: () => {
      const snap = orig.getSnapshot();
      if (snap !== from) {
        from = snap;
        onCalendar = { ...snap, projects: snap.projects.map((p) => ({ ...p, view: "calendar" as const })) };
      }
      return onCalendar;
    },
  };
});

// Drawn for the moment before the project's count comes back, and no part of the calendar.
vi.mock("../components/FirstLoop", () => ({ FirstLoop: () => null }));

import { BoardScreen } from "./BoardScreen";
import { StoreProvider } from "../store/store";
import { loadSnapshot } from "../core/snapshot";
import { __queryCache } from "../core/query";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// The grids the two months draw: whole weeks, so each reaches into its neighbours.
const JULY = { from: "2026-06-28", to: "2026-08-01" };
const AUGUST = { from: "2026-07-26", to: "2026-09-05" };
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

const onGrid = () => [...container.querySelectorAll(".cal__grid .cal__chip")].map((e) => e.getAttribute("title"));
const undated = () => [...container.querySelectorAll(".cal__nodue .cal__chip")].map((e) => e.getAttribute("title"));
/** The reads that carry rows; a `limit: 0` read is a count. */
const rowsAsked = () => hoisted.asked.filter((q) => q.limit !== 0);

const click = (el: Element | null | undefined) => {
  if (!el) throw new Error("nothing to press");
  act(() => { (el as HTMLElement).click(); });
};
const nextMonth = () => click(container.querySelector(`.cal__nav[title="${t("cal.nextMonth")}"]`));

function type(text: string) {
  const box = container.querySelector<HTMLInputElement>(".board__search")!;
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(box, text);
    box.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

const card = (id: number, title: string, day: string | null, status: TaskCard["status"] = "todo"): TaskCard => ({
  ...fixtures[0], id, title, projectId: 1, status, due: day === null ? null : { kind: "day", day },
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
  hoisted.askedDays = [];
  hoisted.found = [];
  hoisted.refuse = false;
  hoisted.gate = null;
  hoisted.tasks = [
    card(1001, "before the grid", "2026-06-27"),
    card(1002, "first day", "2026-06-28"),
    card(1003, "mid month", "2026-07-15", "done"),
    card(1004, "last day", "2026-08-01"),
    card(1005, "next month", "2026-08-20"),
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

describe("the board's calendar view", () => {
  it("reads the days on the grid and the head of the undated, and never the project whole", async () => {
    await open();

    expect(hoisted.askedDays).toEqual([{ projectId: 1, filter: "", ...JULY, text: null, pin: null }]);
    expect(rowsAsked().map((q) => [q.filter, q.sort, q.limit])).toEqual([["due:none", "order", CAP]]);
    expect(onGrid()).toEqual(["first day", "mid month", "last day"]);
    expect(container.querySelector(".cal__grid .cal__more")).toBeNull();
  });

  it("counts the tasks of a day it did not read", async () => {
    hoisted.tasks = [...Array(10)].map((_, n) => card(3001 + n, `D${n + 1}`, "2026-07-15"));
    await open();

    expect(onGrid()).toEqual(["D1", "D2", "D3"]);
    expect([...container.querySelectorAll(".cal__grid .cal__more")].map((e) => e.textContent))
      .toEqual([tf("cal.more", { n: 7 })]);
  });

  it("counts the undated it did not read", async () => {
    await open();

    expect(undated().length).toBe(CAP);
    expect(container.querySelector(".cal__nodue-label")?.textContent).toBe(tf("cal.noDue", { n: UNDATED }));
    expect(container.querySelector(".cal__nodue .cal__more")?.textContent).toBe(tf("cal.more", { n: UNDATED - CAP }));
  });

  it("draws no bucket when every task has a day", async () => {
    hoisted.tasks = hoisted.tasks.filter((tk) => tk.due);
    await open();

    expect(onGrid().length).toBe(3);
    expect(container.querySelector(".cal__nodue")).toBeNull();
  });

  it("reads the next month when turned to it, and keeps what is up until it arrives", async () => {
    await open();
    hoisted.asked = [];
    hoisted.askedDays = [];
    let answer = () => {};
    hoisted.gate = new Promise<void>((r) => { answer = () => r(); });

    nextMonth();
    await settle();
    expect(hoisted.askedDays).toMatchObject([AUGUST]);
    expect(rowsAsked()).toEqual([]);
    expect(onGrid()).toEqual(["last day"]);
    expect(undated().length).toBe(CAP);

    answer();
    await settle();
    expect(onGrid()).toEqual(["last day", "next month"]);
  });

  it("asks core for the filters in both reads", async () => {
    await open();
    hoisted.asked = [];
    hoisted.askedDays = [];

    click(header.querySelector(".filtertoggle"));
    click([...container.querySelectorAll(".filterpanel .filterchip")].find((b) => b.textContent === statusLabel("todo")));
    await settle();

    expect(hoisted.askedDays).toMatchObject([{ ...JULY, filter: "status:todo" }]);
    expect(rowsAsked().map((q) => q.filter)).toEqual(["due:none status:todo"]);
    expect(onGrid()).toEqual(["first day", "last day"]);
  });

  it("hands both reads the words searched for and the task a number names", async () => {
    await open();
    hoisted.found = [1003, 2002];
    type("1004");
    await settle();

    expect(hoisted.askedDays.slice(-1)[0]).toMatchObject({ ...JULY, text: "1004", pin: 1004 });
    expect(rowsAsked().slice(-1)[0]).toMatchObject({ filter: "due:none", text: "1004", pin: 1004 });
    expect(onGrid()).toEqual(["mid month", "last day"]);
    expect(undated()).toEqual(["U2"]);

    hoisted.found = [];
    type("見つからない語");
    await settle();
    expect(hoisted.askedDays.slice(-1)[0]).toMatchObject({ text: "見つからない語", pin: null });
    expect(rowsAsked().slice(-1)[0]).toMatchObject({ text: "見つからない語", pin: null });
    expect(onGrid()).toEqual([]);
    expect(container.querySelector(".cal__nodue")).toBeNull();
  });

  it("says a search could not run, until the box is cleared", async () => {
    await open();
    hoisted.refuse = true;
    type("配色");
    await settle();
    expect(container.textContent).toContain(t("board.searchFailed"));
    expect(onGrid()).toEqual([]);

    type("");
    await settle();
    expect(container.textContent).not.toContain(t("board.searchFailed"));
    expect(onGrid().length).toBe(3);
  });
});
