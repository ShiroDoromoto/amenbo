// @vitest-environment jsdom
// The decision list reads the one page it shows. What these guard is the question sent to core — a limit on
// every read, the offset of the page, the filters, the sort and the search's ids written into it — and that
// what core answers is drawn as it came, with the total beside it.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { DecisionOrderDto, DecisionStateDto } from "../bindings/bindings";
import { PAGE_SIZE } from "../components/Pager";
import { t, tf } from "../core/i18n";

type PageArgs = {
  projectId: number; filter: string; states: DecisionStateDto[]; order: DecisionOrderDto;
  limit: number | null; offset: number; ids: number[] | null; pin: number | null;
};

const hoisted = vi.hoisted(() => ({
  /** Every page asked of core, in order. */
  asked: [] as PageArgs[],
  /** Every other command asked of core. */
  others: [] as string[],
  /** What a word search finds. `null` = core refuses it. */
  found: [] as number[] | null,
  /** How many decisions the project holds, numbered from 1. */
  total: 0,
  /** While set, no page is answered until it resolves. */
  gate: null as Promise<void> | null,
}));

vi.mock("../core/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../core/ipc")>()),
  invoke: async (cmd: string, args: Record<string, unknown>) => {
    if (cmd === "decision_search") {
      if (hoisted.found === null) throw new Error("core refused");
      return hoisted.found;
    }
    if (cmd !== "decision_page") {
      hoisted.others.push(cmd);
      return [];
    }
    const q = args as PageArgs;
    hoisted.asked.push(q);
    if (hoisted.gate) await hoisted.gate;
    const matched = [...Array(hoisted.total)].map((_, n) => hoisted.total - n)
      .filter((id) => q.ids === null || q.ids.includes(id) || id === q.pin)
      .sort((a, b) => Number(b === q.pin) - Number(a === q.pin));
    const end = q.limit === null ? undefined : q.offset + q.limit;
    return {
      decisions: matched.slice(q.offset, end).map((id) => ({
        id, title: `D${id}`, status: "decided", draft: false, supersededBy: [],
        decidedAt: null, createdAt: "2026-07-01T00:00:00Z",
      })),
      totalMatched: matched.length,
    };
  },
}));

const AXIS = {
  id: 7, name: "テーマ", notes: "", role: "none", cardinality: "single", ordered: false, showOnCard: false,
  required: false, sequential: false, appliesTo: "both",
  values: [{ id: 71, name: "メイン", closed: false }, { id: 72, name: "旧版", closed: true }],
};
const WORK_ONLY = { ...AXIS, id: 8, name: "占有", appliesTo: "task", values: [{ id: 81, name: "iOS", closed: false }] };

vi.mock("../core/snapshot", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../core/snapshot")>()),
  inTauri: () => true,
}));
vi.mock("../mock/adapter", () => ({
  dataAdapter: { getProject: (id: number) => ({ id, name: "検証PJ", dimensions: [AXIS, WORK_ONLY] }) },
}));

import { DecisionsScreen } from "./DecisionsScreen";
import { __queryCache, invalidateScopes } from "../core/query";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** Two full pages and a part of a third. */
const TOTAL = PAGE_SIZE * 2 + 20;

let container: HTMLDivElement;
let root: Root;

/** Let the reads land, and the reads their answers set off: a search answers with ids, and the page is asked after. */
async function settle() {
  for (let round = 0; round < 5; round++) {
    await act(async () => { await new Promise((r) => setTimeout(r, 0)); });
  }
}

async function open(projectId = 1) {
  act(() => root.render(createElement(DecisionsScreen, { projectId })));
  await settle();
}

const titles = () =>
  [...container.querySelectorAll("[data-pane-select]")].map((row) => /D\d+/.exec(row.textContent ?? "")?.[0]);
const pagerInfo = () => container.querySelector(".pager__info")?.textContent;
const lastAsked = () => hoisted.asked.slice(-1)[0];
const range = (from: number, to: number, total = TOTAL) => tf("pager.range", { from, to, total });

const click = (el: Element | null | undefined) => {
  if (!el) throw new Error("nothing to press");
  act(() => { (el as HTMLElement).click(); });
};
const next = () => click(container.querySelector('[aria-label="next"]'));
const chips = () => [...container.querySelectorAll(".filterpanel .filterchip")];
const chip = (label: string) => click(chips().find((b) => b.textContent === label));

function type(text: string) {
  const box = container.querySelector<HTMLInputElement>(".board__search")!;
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(box, text);
    box.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

beforeEach(() => {
  // The cache outlives a mount, and a page another test read would be painted without being asked for.
  (__queryCache as unknown as Map<string, unknown>).clear();
  hoisted.asked = [];
  hoisted.others = [];
  hoisted.found = [];
  hoisted.gate = null;
  hoisted.total = TOTAL;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("the decision list", () => {
  it("reads one page and nothing beside it, and draws the total core counted", async () => {
    await open();

    expect(hoisted.asked).toEqual([{
      projectId: 1, filter: "", states: [], order: "numberDesc", limit: PAGE_SIZE, offset: 0, ids: null, pin: null,
    }]);
    expect(hoisted.others).toEqual([]);
    expect(titles().length).toBe(PAGE_SIZE);
    expect(pagerInfo()).toContain(range(1, PAGE_SIZE));
  });

  it("keeps the rows and the pager up until the next page arrives", async () => {
    await open();
    let answer = () => {};
    hoisted.gate = new Promise<void>((r) => { answer = () => r(); });

    next();
    await settle();
    expect(lastAsked()).toMatchObject({ limit: PAGE_SIZE, offset: PAGE_SIZE });
    expect(titles()[0]).toBe(`D${TOTAL}`);
    expect(pagerInfo()).toBeDefined();

    answer();
    await settle();
    expect(titles()[0]).toBe(`D${TOTAL - PAGE_SIZE}`);
    expect(pagerInfo()).toContain(range(PAGE_SIZE + 1, PAGE_SIZE * 2));
  });

  it("asks core for the filters and the sort, from the first page and never from the old one", async () => {
    await open();
    next();
    await settle();
    hoisted.asked = [];

    click(container.querySelector(".filtertoggle"));
    // A closed value is offered, and an axis that classifies tasks alone is not.
    expect(chips().map((b) => b.textContent)).toEqual(expect.arrayContaining(["メイン", "旧版"]));
    expect(chips().map((b) => b.textContent)).not.toContain("iOS");
    chip("旧版");
    await settle();
    expect(hoisted.asked.map((q) => [q.filter, q.states, q.offset])).toEqual([["dim:7=72", [], 0]]);

    chip(t("dec.filterSuperseded"));
    await settle();
    chip(t("dec.status.draft"));
    await settle();
    expect(lastAsked()).toMatchObject({ filter: "dim:7=72", states: ["draft", "superseded"] });

    next();
    await settle();
    hoisted.asked = [];
    const sort = container.querySelector<HTMLSelectElement>("select")!;
    act(() => {
      sort.value = "decidedAsc";
      sort.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await settle();
    expect(hoisted.asked.map((q) => [q.order, q.offset])).toEqual([["decidedAsc", 0]]);
  });

  it("hands core the ids a search found, an empty answer included", async () => {
    await open();
    hoisted.found = [3, 7];
    type("配色");
    await settle();
    expect(lastAsked()).toMatchObject({ ids: [3, 7], pin: null, offset: 0 });
    expect(titles()).toEqual(["D7", "D3"]);

    hoisted.found = [];
    type("見つからない語");
    await settle();
    expect(lastAsked()).toMatchObject({ ids: [] });
    expect(titles()).toEqual([]);
    expect(container.textContent).toContain(t("dec.empty"));
  });

  it("puts the decision a number names ahead of what the words found", async () => {
    await open();
    hoisted.found = [9];
    type("4");
    await settle();
    expect(lastAsked()).toMatchObject({ ids: [9], pin: 4 });
    expect(titles()).toEqual(["D4", "D9"]);
  });

  it("says a search could not run, and narrows nothing by it", async () => {
    await open();
    hoisted.found = null;
    type("配色");
    await settle();
    expect(container.textContent).toContain(t("dec.searchFailed"));
    expect(lastAsked()).toMatchObject({ ids: null });
    expect(titles().length).toBe(PAGE_SIZE);
  });

  it("moves to the last page there is when the total shrinks under it", async () => {
    await open();
    next();
    await settle();
    next();
    await settle();
    expect(pagerInfo()).toContain(range(PAGE_SIZE * 2 + 1, TOTAL));

    hoisted.total = PAGE_SIZE + 5;
    act(() => invalidateScopes(new Set(["decisions"])));
    await settle();
    expect(pagerInfo()).toContain(range(PAGE_SIZE + 1, PAGE_SIZE + 5, PAGE_SIZE + 5));
    expect(titles()).toEqual(["D5", "D4", "D3", "D2", "D1"]);
  });

  it("holds nothing over from the project before", async () => {
    await open();
    next();
    await settle();
    hoisted.asked = [];
    hoisted.gate = new Promise<void>(() => {});

    await open(2);
    expect(titles()).toEqual([]);
    expect(hoisted.asked.map((q) => [q.projectId, q.offset])).toEqual([[2, 0]]);
  });
});
