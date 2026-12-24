// @vitest-environment jsdom
// A searched read's client half, on the decision list's hook. The match itself is core's and is tested there; what
// is at stake here is what the screen is handed around it — a blank box is no search, the last answer stands until
// the next one, and a read core refused is told apart from one that matched nothing.
//
// The task reads hold and report the same way, and the board's own tests cover them view by view.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const hoisted = vi.hoisted(() => ({
  /** The words of each read sent to core, in order. */
  asked: [] as (string | null)[],
  /** The decisions core answers with, by the words. Anything unlisted matches nothing. */
  answers: new Map<string, number[]>(),
  /** Queries core refuses outright (how a broken command looks from here). */
  refuse: new Set<string>(),
}));

/** The decisions of the project, answered where no words are given. */
const EVERY = [7, 8, 9];

vi.mock("./snapshot", async (importOriginal) => {
  const orig = await importOriginal<typeof import("./snapshot")>();
  return { ...orig, inTauri: () => true };
});
vi.mock("./ipc", () => ({
  invoke: (cmd: string, args: { text: string | null }) => {
    if (cmd !== "decision_page") throw new Error(`unexpected command ${cmd}`);
    hoisted.asked.push(args.text);
    if (args.text !== null && hoisted.refuse.has(args.text)) return Promise.reject(new Error("core refused"));
    const ids = args.text === null ? EVERY : hoisted.answers.get(args.text) ?? [];
    return Promise.resolve({ decisions: ids.map((id) => ({ id })), totalMatched: ids.length });
  },
}));

import { __queryCache } from "./query";
import { useHeldDecisionPage } from "./reads";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

/** Render the hook's answer as text: the ids of the page, or the error. */
function Probe({ text }: { text: string }) {
  const { decisions, error } = useHeldDecisionPage({ projectId: 1, text });
  return createElement("span", { id: "out" }, error ? `error:${String(error)}` : `[${decisions.map((d) => d.id).join(",")}]`);
}

const render = (text: string) => act(() => root.render(createElement(Probe, { text })));
const shown = () => container.querySelector("#out")?.textContent;
async function settle() {
  await act(async () => {
    await new Promise((r) => setTimeout(r, 0));
  });
}

beforeEach(() => {
  // The cache outlives a mount, and a page another test read would be painted without being asked for.
  (__queryCache as unknown as Map<string, unknown>).clear();
  hoisted.asked.length = 0;
  hoisted.answers.clear();
  hoisted.refuse.clear();
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("a searched page of decisions", () => {
  it("is not searched while the box is blank", async () => {
    render("   ");
    await settle();
    expect(shown()).toBe("[7,8,9]");
    expect(hoisted.asked).toEqual([null]);
  });

  it("holds what core matched, and matching nothing is an answer", async () => {
    hoisted.answers.set("計測", [7, 9]);
    render("計測");
    await settle();
    expect(shown()).toBe("[7,9]");

    render("見つからない語");
    await settle();
    expect(shown()).toBe("[]");
  });

  it("keeps the previous answer up while the next one is in flight", async () => {
    hoisted.answers.set("配", [7]);
    hoisted.answers.set("配送", [9]);
    render("配");
    await settle();
    expect(shown()).toBe("[7]");

    render("配送");
    expect(shown()).toBe("[7]");
    await settle();
    expect(shown()).toBe("[9]");
  });

  it("reports a refused read, and holds no earlier answer in its place", async () => {
    hoisted.answers.set("前", [7]);
    render("前");
    await settle();
    hoisted.refuse.add("落ちる語");
    render("落ちる語");
    await settle();
    expect(shown()).toContain("error:");

    render("次の語");
    expect(shown()).toBe("[]");
  });

  it("sends the words trimmed, so trailing space does not make a second read of the same search", async () => {
    hoisted.answers.set("前提", [9]);
    render("前提");
    await settle();
    render("  前提  ");
    await settle();
    expect(shown()).toBe("[9]");
    expect(hoisted.asked).toEqual(["前提"]);
  });
});
