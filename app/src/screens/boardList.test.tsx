// @vitest-environment jsdom
// The board's list view reads the one page it shows. Reading the project whole is what made it fail once a
// project held more tasks than SQLite takes variables, so what these guard is the question sent to core — a
// limit on every read, the offset of the page, the filters and the search's ids written into it — and what
// stays on the screen while the next answer is on its way.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { PAGE_SIZE } from "../components/Pager";
import { statusLabel, tf } from "../core/i18n";
import { tasks as fixtures } from "../mock/data";
import type { TaskCard } from "../mock/types";

type PageArgs = {
  projectId: number | null; filter: string; limit: number | null; offset: number;
  ids: number[] | null; pin: number | null;
};

const hoisted = vi.hoisted(() => ({
  /** Every page asked of core, in order. */
  asked: [] as PageArgs[],
  /** Every word search asked of core, in order. */
  searched: [] as string[],
  /** What a word search finds. */
  found: [] as number[],
  /** The project's tasks, in list order. */
  tasks: [] as TaskCard[],
  /** While set, no page of rows is answered until it resolves; the counts still are. */
  gate: null as Promise<void> | null,
}));

vi.mock("../core/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../core/ipc")>()),
  invoke: async (cmd: string, args: Record<string, unknown>) => {
    if (cmd === "task_search") {
      hoisted.searched.push(args.text as string);
      return hoisted.found;
    }
    if (cmd === "project_bound_folders") {
      return [{ id: 1, path: "/repo", exists: true, mismatch: null, legacy: false, pointerMissing: false, foreign: null }];
    }
    if (cmd !== "task_page") return [];
    const q = args as PageArgs;
    hoisted.asked.push(q);
    if (hoisted.gate && q.limit !== 0) await hoisted.gate;
    const status = /status:(\S+)/.exec(q.filter)?.[1].split(",");
    const matched = hoisted.tasks
      .filter((t) => !status || status.includes(t.status))
      .filter((t) => q.ids === null || q.ids.includes(t.id) || t.id === q.pin)
      .sort((a, b) => Number(b.id === q.pin) - Number(a.id === q.pin));
    const end = q.limit === null ? undefined : q.offset + q.limit;
    return { tasks: matched.slice(q.offset, end), totalMatched: matched.length, offset: q.offset, limit: q.limit };
  },
}));

// The screens are inside Tauri, so their reads go to the core above; the project opens on the list.
vi.mock("../core/snapshot", async (importOriginal) => {
  const orig = await importOriginal<typeof import("../core/snapshot")>();
  let from: unknown;
  let onList: ReturnType<typeof orig.getSnapshot>;
  return {
    ...orig,
    inTauri: () => true,
    getSnapshot: () => {
      const snap = orig.getSnapshot();
      if (snap !== from) {
        from = snap;
        onList = { ...snap, projects: snap.projects.map((p) => ({ ...p, view: "list" as const })) };
      }
      return onList;
    },
  };
});

// Drawn for the moment before the project's count comes back, and no part of the list.
vi.mock("../components/FirstLoop", () => ({ FirstLoop: () => null }));

import { BoardScreen } from "./BoardScreen";
import { StoreProvider } from "../store/store";
import { loadSnapshot } from "../core/snapshot";
import { __queryCache, invalidateScopes } from "../core/query";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** Two full pages and a part of a third. */
const TOTAL = PAGE_SIZE * 2 + 20;

let container: HTMLDivElement;
/** The shell's header row, where the screen puts its toolbar. */
let header: HTMLDivElement;
let root: Root;

/** Let the reads land, and the reads their answers set off: a search answers with ids, and the page is asked after. */
async function settle() {
  for (let round = 0; round < 5; round++) {
    await act(async () => { await new Promise((r) => setTimeout(r, 0)); });
  }
}

async function open(projectId = 1) {
  act(() => root.render(createElement(
    StoreProvider, null,
    createElement(BoardScreen, {
      projectId, headerSlot: header, selectedTaskId: null, onSelectTask: () => {}, selectedDecisionId: null,
      onSelectDecision: () => {}, onComposeTask: () => {}, onOpenSettings: () => {}, onStartTerminal: () => {},
      onOpenAutomations: () => {},
    }),
  )));
  await settle();
}

const titles = () => [...container.querySelectorAll(".list .row__title")].map((e) => e.textContent);
const pagerInfo = () => container.querySelector(".pager__info")?.textContent;
/** The pages of rows asked for; a `limit: 0` read is a count and carries none. */
const pagesAsked = () => hoisted.asked.filter((q) => q.limit !== 0);
const lastAsked = () => pagesAsked().slice(-1)[0];
const range = (from: number, to: number, total = TOTAL) => tf("pager.range", { from, to, total });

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

beforeAll(async () => {
  await loadSnapshot();
});

beforeEach(() => {
  // The cache outlives a mount, and a page another test read would be painted without being asked for.
  (__queryCache as unknown as Map<string, unknown>).clear();
  hoisted.asked = [];
  hoisted.searched = [];
  hoisted.found = [];
  hoisted.gate = null;
  hoisted.tasks = [...Array(TOTAL)].map((_, n) => ({
    ...fixtures[0], id: 1001 + n, title: `T${n + 1}`, projectId: 1, status: n === 0 ? "done" as const : "todo" as const,
  }));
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

describe("the board's list view", () => {
  it("reads one page, and never the project whole", async () => {
    await open();

    expect(titles().length).toBe(PAGE_SIZE);
    expect(pagerInfo()).toContain(range(1, PAGE_SIZE));
    expect(hoisted.asked.filter((q) => q.limit === null)).toEqual([]);
    expect(pagesAsked().map((q) => [q.limit, q.offset])).toEqual([[PAGE_SIZE, 0]]);
  });

  it("keeps the rows and the pager up until the next page arrives", async () => {
    await open();
    let answer = () => {};
    hoisted.gate = new Promise<void>((r) => { answer = () => r(); });

    next();
    await settle();
    expect(lastAsked()).toMatchObject({ limit: PAGE_SIZE, offset: PAGE_SIZE });
    expect(titles()[0]).toBe("T1");
    expect(pagerInfo()).toBeDefined();

    answer();
    await settle();
    expect(titles()[0]).toBe(`T${PAGE_SIZE + 1}`);
    expect(pagerInfo()).toContain(range(PAGE_SIZE + 1, PAGE_SIZE * 2));
  });

  it("asks core for the filters, from the first page and never from the old one", async () => {
    await open();
    next();
    await settle();
    hoisted.asked = [];

    click(header.querySelector(".filtertoggle"));
    click([...container.querySelectorAll(".filterpanel .filterchip")].find((b) => b.textContent === statusLabel("todo")));
    await settle();

    expect(pagesAsked().map((q) => [q.filter, q.offset])).toEqual([["status:todo", 0]]);
    expect(titles()[0]).toBe("T2");
    expect(pagerInfo()).toContain(range(1, PAGE_SIZE, TOTAL - 1));
  });

  it("hands core the ids a search found, an empty answer included", async () => {
    await open();
    hoisted.found = [1003, 1007];
    type("配色");
    await settle();
    expect(lastAsked()).toMatchObject({ ids: [1003, 1007], pin: null, offset: 0 });
    expect(titles()).toEqual(["T3", "T7"]);

    hoisted.found = [];
    type("見つからない語");
    await settle();
    expect(lastAsked()).toMatchObject({ ids: [] });
    expect(titles()).toEqual([]);
  });

  it("puts the task a number names ahead of what the words found", async () => {
    await open();
    hoisted.found = [1003];
    type("1007");
    await settle();

    expect(lastAsked()).toMatchObject({ ids: [1003], pin: 1007 });
    expect(titles()).toEqual(["T7", "T3"]);
  });

  it("asks the search again when a task moves while it is up", async () => {
    await open();
    hoisted.found = [1003];
    type("前提");
    await settle();
    expect(titles()).toEqual(["T3"]);

    hoisted.found = [1003, 1004];
    act(() => invalidateScopes(new Set(["tasks"])));
    await settle();
    expect(hoisted.searched.filter((text) => text === "前提").length).toBe(2);
    expect(titles()).toEqual(["T3", "T4"]);
  });

  it("moves to the last page there is when the total shrinks under it", async () => {
    await open();
    next();
    await settle();
    next();
    await settle();
    expect(pagerInfo()).toContain(range(PAGE_SIZE * 2 + 1, TOTAL));

    hoisted.tasks = hoisted.tasks.slice(0, PAGE_SIZE + 5);
    act(() => invalidateScopes(new Set(["tasks"])));
    await settle();
    expect(pagerInfo()).toContain(range(PAGE_SIZE + 1, PAGE_SIZE + 5, PAGE_SIZE + 5));
    expect(titles()[0]).toBe(`T${PAGE_SIZE + 1}`);
  });

  it("holds nothing over from the project before", async () => {
    await open();
    next();
    await settle();
    hoisted.asked = [];
    hoisted.gate = new Promise<void>(() => {});

    await open(2);
    expect(titles()).toEqual([]);
    expect(pagesAsked().map((q) => [q.projectId, q.offset])).toEqual([[2, 0]]);
  });
});
