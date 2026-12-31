// @vitest-environment jsdom
// The board's columns, while a search or a filter is up and while none is. What these guard is the question the
// board sends to core — no column read whole, the words searched for and the pinned task written into every read —
// and what the columns draw from the answers, up to and including the moment before the next one arrives.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { priorityLabel, t, tf } from "../core/i18n";
import { tasks as fixtures } from "../mock/data";
import type { TaskDependencyEndsDto } from "../bindings/bindings";
import type { Status, TaskCard } from "../mock/types";

type BoardArgs = { projectId: number; filter: string; text: string | null; pin: number | null };
type PageArgs = {
  projectId: number | null; filter: string; sort: string; limit: number | null; offset: number;
  text: string | null; pin: number | null;
};

const hoisted = vi.hoisted(() => ({
  /** Every page asked of core, in order. */
  asked: [] as PageArgs[],
  /** Every read of the open columns asked of core, in order. */
  boards: [] as BoardArgs[],
  /** The tasks the words match, whatever they are. */
  found: [] as number[],
  /** Whether core refuses every read with words in it. */
  refuse: false,
  /** The project's tasks, in the order core gives them. */
  tasks: [] as TaskCard[],
  /** How many of the todo column core says are ready to start, whatever the cards say. */
  ready: 0,
  /** What joins them, given with every read of the open columns, whether or not it was narrowed. */
  dependencies: [] as TaskDependencyEndsDto[],
  /** While set, no page of rows is answered until it resolves; the counts still are. */
  gate: null as Promise<void> | null,
  /** Every command asked for, by name. */
  commands: new Set<string>(),
  /** The one classification axis of the projects, drawn on the cards. */
  axis: {
    id: 1, name: "プロダクト", notes: "", cardinality: "single" as const, role: "none" as const, ordered: false,
    showOnCard: true, required: false, sequential: false, appliesTo: "task" as const,
    values: [{ id: 11, name: "本体", closed: false }, { id: 12, name: "サイト", closed: false }],
  },
}));

vi.mock("../core/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../core/ipc")>()),
  invoke: async (cmd: string, args: Record<string, unknown>) => {
    hoisted.commands.add(cmd);
    if (cmd === "project_bound_folders") {
      return [{ id: 1, path: "/repo", exists: true, mismatch: null, legacy: false, pointerMissing: false, foreign: null }];
    }
    const matching = (q: BoardArgs | PageArgs) => {
      const status = /status:(\S+)/.exec(q.filter)?.[1].split(",");
      const values = [...q.filter.matchAll(/dim:1=(\d+)/g)].map((m) => Number(m[1]));
      return hoisted.tasks
        .filter((t) => !status || status.includes(t.status))
        .filter((t) => values.length === 0 || t.dimensionValues.some((v) => values.includes(v.valueId)))
        .filter((t) => q.text === null || hoisted.found.includes(t.id) || t.id === q.pin)
        .sort((a, b) => Number(b.id === q.pin) - Number(a.id === q.pin));
    };
    if (cmd === "board_page") {
      const q = args as BoardArgs;
      hoisted.boards.push(q);
      if (hoisted.refuse && q.text !== null) throw new Error("core refused");
      if (hoisted.gate) await hoisted.gate;
      const matched = matching(q);
      const column = (st: Status) => {
        const held = matched.filter((t) => t.status === st);
        const inColumn = (id: number) => held.some((t) => t.id === id);
        return {
          tasks: held.slice(0, 50), total: held.length, ready: st === "todo" ? hoisted.ready : 0,
          dependencies: hoisted.dependencies.filter((d) => inColumn(d.taskId) && inColumn(d.blockedById)),
        };
      };
      return { todo: column("todo"), inProgress: column("in_progress"), blocked: column("blocked") };
    }
    if (cmd !== "task_page") return [];
    const q = args as PageArgs;
    hoisted.asked.push(q);
    if (hoisted.refuse && q.text !== null) throw new Error("core refused");
    if (hoisted.gate && q.limit !== 0) await hoisted.gate;
    const matched = matching(q);
    if (q.sort === "-completed") matched.sort((a, b) => (b.completedAt ?? "").localeCompare(a.completedAt ?? ""));
    matched.sort((a, b) => Number(b.id === q.pin) - Number(a.id === q.pin));
    const end = q.limit === null ? undefined : q.offset + q.limit;
    return { tasks: matched.slice(q.offset, end), totalMatched: matched.length, offset: q.offset, limit: q.limit, dependencies: [] };
  },
}));

// The screens are inside Tauri, so their reads go to the core above; the project opens on the board.
vi.mock("../core/snapshot", async (importOriginal) => {
  const orig = await importOriginal<typeof import("../core/snapshot")>();
  let from: unknown;
  let onBoard: ReturnType<typeof orig.getSnapshot>;
  return {
    ...orig,
    inTauri: () => true,
    getSnapshot: () => {
      const snap = orig.getSnapshot();
      if (snap !== from) {
        from = snap;
        onBoard = {
          ...snap,
          projects: snap.projects.map((p) => ({ ...p, view: "board" as const, dimensions: [hoisted.axis] })),
        };
      }
      return onBoard;
    },
  };
});

// Drawn for the moment before the project's count comes back, and no part of the columns.
vi.mock("../components/FirstLoop", () => ({ FirstLoop: () => null }));

import { BoardScreen } from "./BoardScreen";
import { DROP_ATTR } from "./boardDrag";
import { StoreProvider } from "../store/store";
import { loadSnapshot } from "../core/snapshot";
import { __queryCache } from "../core/query";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** What the closed column stacks at most. */
const CAP = 20;
const DONE = 30;
/** The two open tasks, the done (a later id completed later) and the two rejected. */
const TODO = [1001, 1002];
const doneId = (n: number) => 2000 + n;
const REJECTED = [3001, 3002];

let container: HTMLDivElement;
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

function type(text: string) {
  const box = container.querySelector<HTMLInputElement>(".board__search")!;
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(box, text);
    box.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

const column = (st: Status) => container.querySelector(`.column[${DROP_ATTR}="${st}"]`)!;
const cards = (st: Status) => [...column(st).querySelectorAll(".card__title")].map((e) => e.textContent);
const count = (st: Status) => column(st).querySelector(".column__count")?.textContent;
const note = (st: Status) => column(st).querySelector(".column__note")?.textContent;
/** The pages of rows asked for; a `limit: 0` read is a count and carries none. */
const pagesAsked = () => hoisted.asked.filter((q) => q.limit !== 0);

beforeAll(async () => {
  await loadSnapshot();
});

beforeEach(() => {
  // The cache outlives a mount, and a page another test read would be painted without being asked for.
  (__queryCache as unknown as Map<string, unknown>).clear();
  hoisted.asked = [];
  hoisted.boards = [];
  hoisted.found = [];
  hoisted.refuse = false;
  hoisted.dependencies = [];
  hoisted.ready = 0;
  hoisted.gate = null;
  hoisted.commands.clear();
  const task = (id: number, status: Status, completedAt: string | null = null): TaskCard =>
    ({ ...fixtures[0], id, title: `T${id}`, projectId: 1, status, completedAt });
  hoisted.tasks = [
    ...TODO.map((id) => task(id, "todo")),
    ...[...Array(DONE)].map((_, n) => task(doneId(n), "done", `2026-06-01T00:00:${String(n).padStart(2, "0")}Z`)),
    ...REJECTED.map((id) => task(id, "rejected")),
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
});

describe("the figure beside a column's count", () => {
  it("is core's count of the ready in the todo column, and in no other open one", async () => {
    const other = (id: number, status: Status): TaskCard => ({ ...hoisted.tasks[0], id, title: `T${id}`, status });
    hoisted.tasks = [...hoisted.tasks, other(4001, "in_progress"), other(4002, "blocked")];
    // Past the cards the column was given: the figure is core's, and not counted from them.
    hoisted.ready = 7;
    await open();

    expect(count("todo")).toBe(String(TODO.length));
    expect(note("todo")).toBe(tf("board.readyCount", { n: 7 }));
    expect([count("in_progress"), note("in_progress")]).toEqual(["1", undefined]);
    expect([count("blocked"), note("blocked")]).toEqual(["1", undefined]);
    expect(note("done")).toBe(tf("board.rejectedCount", { n: REJECTED.length }));
  });

  it("says that nothing is ready, and says nothing of an empty column", async () => {
    await open();
    expect(note("todo")).toBe(tf("board.readyCount", { n: 0 }));

    type("見つからない語");
    await settle();
    expect(count("todo")).toBe("0");
    expect(note("todo")).toBeUndefined();
  });
});

describe("the board being searched", () => {
  it("reads the head of the open and of the closed, narrowed to the words", async () => {
    await open();
    hoisted.asked = [];
    hoisted.found = hoisted.tasks.map((t) => t.id).filter((id) => id !== TODO[1]);
    type("配色");
    await settle();

    expect(hoisted.boards.filter((q) => q.text !== null)).toEqual([{ projectId: 1, filter: "", text: "配色", pin: null }]);
    expect(pagesAsked().filter((q) => q.text !== null).map((q) => [q.filter, q.sort, q.limit, q.text])).toEqual([
      ["status:done", "-completed", CAP, "配色"],
      ["status:rejected", "order", CAP, "配色"],
    ]);
    expect(hoisted.asked.filter((q) => q.limit === null)).toEqual([]);

    expect(cards("todo")).toEqual([`T${TODO[0]}`]);
    expect(cards("done")).toEqual([...Array(CAP)].map((_, n) => `T${doneId(DONE - 1 - n)}`));
    expect(count("done")).toBe(String(DONE));
    expect(note("done")).toBe(tf("board.rejectedCount", { n: REJECTED.length }));
  });

  it("empties the columns when the search finds nothing", async () => {
    await open();
    type("見つからない語");
    await settle();

    expect(cards("todo")).toEqual([]);
    expect(cards("done")).toEqual([]);
    expect(count("done")).toBe("0");
  });

  it("says a search could not run, with no card up", async () => {
    await open();
    hoisted.refuse = true;
    type("配色");
    await settle();
    expect(container.textContent).toContain(t("board.searchFailed"));
    expect(cards("todo")).toEqual([]);
    expect(cards("done")).toEqual([]);

    type("");
    await settle();
    expect(container.textContent).not.toContain(t("board.searchFailed"));
    expect(cards("todo").length).toBe(TODO.length);
  });

  it("puts the closed task a number names first, past a full column of done", async () => {
    await open();
    hoisted.found = [...Array(DONE)].map((_, n) => doneId(n));
    for (const id of [doneId(0), REJECTED[1]]) {
      type(String(id));
      await settle();
      expect(cards("done").length).toBe(CAP);
      expect(cards("done")[0]).toBe(`T${id}`);
      expect(cards("todo")).toEqual([]);
    }
  });

  it("keeps the columns up until the next answer arrives", async () => {
    await open();
    hoisted.found = [TODO[0], doneId(3)];
    type("前");
    await settle();
    let answer = () => {};
    hoisted.gate = new Promise<void>((r) => { answer = () => r(); });

    hoisted.found = [TODO[1], doneId(4)];
    type("前提");
    await settle();
    expect(cards("todo")).toEqual([`T${TODO[0]}`]);
    expect(cards("done")).toEqual([`T${doneId(3)}`]);

    answer();
    await settle();
    expect(cards("todo")).toEqual([`T${TODO[1]}`]);
    expect(cards("done")).toEqual([`T${doneId(4)}`]);
  });
});

describe("the board's classification", () => {
  /** What a card says it is filed under, by the title it carries. */
  const filedUnder = (title: string) => {
    const card = [...container.querySelectorAll(".card")]
      .find((c) => c.querySelector(".card__title")?.textContent === title);
    return hoisted.axis.values.map((v) => v.name).filter((name) => card?.textContent?.includes(name));
  };

  beforeEach(() => {
    const on = new Map([[TODO[0], 11], [TODO[1], 12], [doneId(DONE - 1), 11]]);
    hoisted.tasks = hoisted.tasks.map((t) => {
      const valueId = on.get(t.id);
      return valueId === undefined ? t : { ...t, dimensionValues: [{ dimensionId: 1, valueId }] };
    });
  });

  it("is drawn from the cards that were read, with nothing else asked for", async () => {
    await open();
    expect(filedUnder(`T${TODO[0]}`)).toEqual(["本体"]);
    expect(filedUnder(`T${TODO[1]}`)).toEqual(["サイト"]);
    expect(filedUnder(`T${doneId(DONE - 1)}`)).toEqual(["本体"]);
    expect(filedUnder(`T${doneId(0)}`)).toEqual([]);
    expect(hoisted.commands).not.toContain("project_dimension_assignments");
  });

  it("narrows every column in core's query, the open ones included", async () => {
    await open();
    act(() => { header.querySelector<HTMLElement>(".filtertoggle")!.click(); });
    hoisted.asked = [];
    hoisted.boards = [];
    const chip = [...container.querySelectorAll<HTMLElement>(".filterpanel .filterchip")]
      .find((b) => b.textContent === "本体")!;
    act(() => { chip.click(); });
    await settle();

    expect(hoisted.boards.map((q) => q.filter)).toEqual(["dim:1=11"]);
    expect(pagesAsked().map((q) => q.filter)).toEqual(["status:done dim:1=11", "status:rejected dim:1=11"]);
    expect(cards("todo")).toEqual([`T${TODO[0]}`]);
    expect(cards("done")).toEqual([`T${doneId(DONE - 1)}`]);
    expect(count("done")).toBe("1");
  });
});

describe("the lines between tasks that wait on each other", () => {
  const [FIRST, SECOND, FREE] = [1001, 1002, 1003];
  const [LATE, EARLY] = [1101, 1102];
  /** What the board draws with nothing narrowing it, and narrowed: the cards core gave, without the lines. */
  const CHAINED = { todo: [FIRST, SECOND, FREE], doing: [EARLY, LATE], links: 4 };
  const PLAIN = { ...CHAINED, links: 0 };

  const ids = (st: Status) => cards(st).map((title) => Number(title?.slice(1)));
  const drawn = () => ({
    todo: ids("todo"),
    doing: ids("in_progress"),
    links: container.querySelectorAll(".chain--first, .chain--middle, .chain--last").length,
  });
  const dots = () => container.querySelectorAll(".chain__dot").length;
  /** The cards that say they are waiting, through their own chip. */
  const waiting = () => container.querySelectorAll(".card .chip--block").length;
  const click = (el: Element | null | undefined) => {
    if (!el) throw new Error("nothing to press");
    act(() => { (el as HTMLElement).click(); });
  };

  beforeEach(() => {
    const task = (id: number, status: Status, blocker?: number): TaskCard => ({
      ...fixtures[0], id, title: `T${id}`, projectId: 1, status, priority: "high", ready: blocker === undefined,
      blockedBy: blocker === undefined ? [] : [{ id: blocker, name: `T${blocker}`, status }],
    });
    hoisted.tasks = [
      task(FIRST, "todo"), task(SECOND, "todo", FIRST), task(FREE, "todo"),
      task(EARLY, "in_progress"), task(LATE, "in_progress", EARLY),
    ];
    hoisted.dependencies = [
      { taskId: SECOND, blockedById: FIRST }, { taskId: LATE, blockedById: EARLY },
    ];
  });

  it.each([
    ["words are", "配色", PLAIN],
    // The task the number names comes first.
    ["a number is", String(SECOND), { ...PLAIN, todo: [SECOND, FIRST, FREE] }],
  ])("go while %s searched for, and come back after", async (_, text, narrowed) => {
    await open();
    expect(drawn()).toEqual(CHAINED);
    expect(dots()).toBe(4);
    expect(waiting()).toBe(2);

    hoisted.found = hoisted.tasks.map((t) => t.id);
    type(text);
    await settle();
    expect(drawn()).toEqual(narrowed);
    expect(dots()).toBe(0);
    expect(waiting()).toBe(2);

    type("");
    await settle();
    expect(drawn()).toEqual(CHAINED);
  });

  it("go while a filter value is chosen, and come back once it is let go", async () => {
    await open();
    click(header.querySelector(".filtertoggle"));
    expect(drawn()).toEqual(CHAINED);

    const high = () => [...container.querySelectorAll(".filterpanel .filterchip")]
      .find((b) => b.textContent === priorityLabel("high"));
    click(high());
    await settle();
    expect(drawn()).toEqual(PLAIN);
    expect(dots()).toBe(0);
    expect(waiting()).toBe(2);

    click(high());
    await settle();
    expect(drawn()).toEqual(CHAINED);
  });
});

describe("an open column", () => {
  const TOTAL = 60;
  const CARDS = 50;
  const id = (n: number) => 4000 + n;
  const todo = (n: number, over: Partial<TaskCard> = {}): TaskCard =>
    ({ ...fixtures[0], id: id(n), title: `T${id(n)}`, projectId: 1, status: "todo", ready: true, blockedBy: [], ...over });
  const seeMore = () => column("todo").querySelector<HTMLElement>(".column__seeall");

  it("draws the cards in the order core gave them", async () => {
    hoisted.tasks = [
      todo(3, { ready: false, assignee: { name: "Alice", kind: "ai" } }),
      todo(1, { assignee: null }),
      todo(2, { assignee: { name: "Alice", kind: "human" } }),
    ];
    await open();
    expect(cards("todo")).toEqual([3, 1, 2].map((n) => `T${id(n)}`));
    expect(count("todo")).toBe("3");
    expect(seeMore()).toBeNull();
  });

  it("counts every task it holds, and sends the ones it was not given to the list", async () => {
    hoisted.tasks = [...Array(TOTAL)].map((_, n) => todo(n));
    await open();
    expect(cards("todo").length).toBe(CARDS);
    expect(count("todo")).toBe(String(TOTAL));
    expect(count("in_progress")).toBe("0");
    expect(seeMore()?.textContent).toBe(tf("board.seeMoreInList", { n: TOTAL - CARDS }));

    act(() => { seeMore()!.click(); });
    await settle();
    expect(container.querySelector(".board")).toBeNull();
    expect(container.querySelector(".list")).not.toBeNull();
  });

  it("runs the line on down from the last card where its chain goes on past it", async () => {
    hoisted.tasks = [...Array(TOTAL)].map((_, n) => todo(n));
    hoisted.dependencies = [{ taskId: id(CARDS), blockedById: id(CARDS - 1) }];
    await open();
    const joined = [...column("todo").querySelectorAll(".chain--first, .chain--middle, .chain--last")];
    expect(joined.map((e) => [e.querySelector(".card__title")?.textContent, e.className]))
      .toEqual([[`T${id(CARDS - 1)}`, "chain chain--first"]]);
  });
});
