// @vitest-environment jsdom
// The inbox and its archive are read one page at a time. What these guard is turning to a page nobody has read
// yet: the page asked for is the one that opens, and what was up stays up until it arrives.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { PAGE_SIZE } from "../components/Pager";
import { t, tf } from "../core/i18n";
import { tasks as fixtures } from "../mock/data";
import type { TaskCard } from "../mock/types";

type Asked = { cmd: string; limit: number; offset: number };

const hoisted = vi.hoisted(() => ({
  /** Every page asked of core, in order. */
  asked: [] as Asked[],
  inbox: [] as TaskCard[],
  archived: [] as TaskCard[],
  /** While set, no page is answered until it resolves. */
  gate: null as Promise<void> | null,
}));

vi.mock("../core/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../core/ipc")>()),
  invoke: async (cmd: string, args: Record<string, unknown>) => {
    if (cmd !== "inbox_page" && cmd !== "inbox_archived_page") return [];
    const { limit, offset } = args as { limit: number; offset: number };
    hoisted.asked.push({ cmd, limit, offset });
    if (hoisted.gate) await hoisted.gate;
    if (cmd === "inbox_page") {
      const items = hoisted.inbox.slice(offset, offset + limit).map((task) => ({ task, triggeredAt: null, unread: false }));
      return { items, total: hoisted.inbox.length };
    }
    return { tasks: hoisted.archived.slice(offset, offset + limit), totalMatched: hoisted.archived.length, offset, limit };
  },
}));

// The screen is inside Tauri, so its reads go to the core above.
vi.mock("../core/snapshot", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../core/snapshot")>()),
  inTauri: () => true,
}));

import { ListScreen } from "./ListScreen";
import { StoreProvider } from "../store/store";
import { loadSnapshot } from "../core/snapshot";
import { __queryCache, invalidateQueries } from "../core/query";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** Two full pages and a part of a third. */
const TOTAL = PAGE_SIZE * 2 + 20;

let container: HTMLDivElement;
/** The shell's header row, where the screen puts its tabs. */
let header: HTMLDivElement;
let root: Root;

async function settle() {
  for (let round = 0; round < 5; round++) {
    await act(async () => { await new Promise((r) => setTimeout(r, 0)); });
  }
}

async function open() {
  act(() => root.render(createElement(
    StoreProvider, null,
    createElement(ListScreen, { viewId: "inbox", headerSlot: header, selectedTaskId: null, onSelectTask: () => {} }),
  )));
  await settle();
}

const titles = () => [...container.querySelectorAll(".list .row__title")].map((e) => e.textContent);
const pagerInfo = () => container.querySelector(".pager__info")?.textContent;
const range = (from: number, to: number, total = TOTAL) => tf("pager.range", { from, to, total });

const click = (el: Element | null | undefined) => {
  if (!el) throw new Error("nothing to press");
  act(() => { (el as HTMLElement).click(); });
};
const press = (label: "next" | "last") => click(container.querySelector(`[aria-label="${label}"]`));
const openArchive = () =>
  click([...header.querySelectorAll(".viewtab")].find((b) => b.textContent === t("list.tabArchived")));

const cards = (prefix: string, from: number): TaskCard[] =>
  [...Array(TOTAL)].map((_, n) => ({ ...fixtures[0], id: from + n, title: `${prefix}${n + 1}` }));

beforeAll(async () => {
  await loadSnapshot();
});

beforeEach(() => {
  // The cache outlives a mount, and a page another test read would be painted without being asked for.
  (__queryCache as unknown as Map<string, unknown>).clear();
  hoisted.asked = [];
  hoisted.gate = null;
  hoisted.inbox = cards("I", 1001);
  hoisted.archived = cards("A", 2001);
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

describe("paging the inbox and its archive", () => {
  it("opens the next page on the first press, keeping the rows and the pager up until it arrives", async () => {
    await open();
    let answer = () => {};
    hoisted.gate = new Promise<void>((r) => { answer = () => r(); });

    press("next");
    await settle();
    expect(titles()[0]).toBe("I1");
    expect(pagerInfo()).toBeDefined();

    answer();
    await settle();
    expect(titles()[0]).toBe(`I${PAGE_SIZE + 1}`);
    expect(pagerInfo()).toContain(range(PAGE_SIZE + 1, PAGE_SIZE * 2));
    expect(hoisted.asked.map((q) => q.offset)).toEqual([0, PAGE_SIZE]);
  });

  it("opens the last page on the first press", async () => {
    await open();
    press("last");
    await settle();
    expect(titles()[0]).toBe(`I${PAGE_SIZE * 2 + 1}`);
    expect(pagerInfo()).toContain(range(PAGE_SIZE * 2 + 1, TOTAL));
  });

  it("turns the archive's pages the same way, from its first", async () => {
    await open();
    press("next");
    await settle();
    hoisted.asked = [];

    openArchive();
    await settle();
    expect(titles()[0]).toBe("A1");
    press("next");
    await settle();
    expect(titles()[0]).toBe(`A${PAGE_SIZE + 1}`);
    expect(hoisted.asked).toEqual([
      { cmd: "inbox_archived_page", limit: PAGE_SIZE, offset: 0 },
      { cmd: "inbox_archived_page", limit: PAGE_SIZE, offset: PAGE_SIZE },
    ]);
  });

  it("holds none of the inbox's rows over into the archive", async () => {
    await open();
    hoisted.gate = new Promise<void>(() => {});
    openArchive();
    await settle();
    expect(titles()).toEqual([]);
    expect(pagerInfo()).toBeUndefined();
  });

  it("moves to the last page there is when the total shrinks under it", async () => {
    await open();
    press("last");
    await settle();

    hoisted.inbox = hoisted.inbox.slice(0, PAGE_SIZE + 5);
    act(() => invalidateQueries((k) => k[0] === "smartView"));
    await settle();
    expect(titles()[0]).toBe(`I${PAGE_SIZE + 1}`);
    expect(pagerInfo()).toContain(range(PAGE_SIZE + 1, PAGE_SIZE + 5, PAGE_SIZE + 5));
  });
});
