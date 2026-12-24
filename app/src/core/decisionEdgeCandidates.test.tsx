// @vitest-environment jsdom
// The read behind the edge picker. Which decisions come back, and how many, is core's and is tested there; what
// is at stake here is what the hook asks for, and what it hands on while an answer is out: no answer yet, an
// answer with nothing in it and a failed read each draw something different.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const hoisted = vi.hoisted(() => ({
  /** What the hook sent to core, in order. */
  asked: [] as Array<{ decisionId: number; text: string }>,
  /** Texts core refuses. */
  refuse: new Set<string>(),
}));

vi.mock("./snapshot", async (importOriginal) => {
  const orig = await importOriginal<typeof import("./snapshot")>();
  return { ...orig, inTauri: () => true };
});
vi.mock("./ipc", () => ({
  invoke: (cmd: string, args: { decisionId: number; text: string }) => {
    if (cmd !== "decision_edge_candidates") throw new Error(`unexpected command ${cmd}`);
    hoisted.asked.push(args);
    if (hoisted.refuse.has(args.text)) return Promise.reject(new Error("core refused"));
    return Promise.resolve([{ id: args.decisionId * 100 + args.text.length }]);
  },
}));

import { useDecisionEdgeCandidates } from "./reads";
import { invalidateScopes } from "./query";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

function Probe({ id, text }: { id: number; text: string }) {
  const { candidates, error } = useDecisionEdgeCandidates(id, text);
  const said = candidates === null ? "none yet" : candidates.map((c) => c.id).join(",");
  return createElement("span", null, error === undefined ? said : `${said} / ${String(error)}`);
}

// Each case takes decisions of its own: the query cache outlives a test.
const render = (id: number, text: string) => act(() => root.render(createElement(Probe, { id, text })));
const shown = () => container.textContent;
async function settle() {
  await act(async () => { await new Promise((r) => setTimeout(r, 0)); });
}

beforeEach(() => {
  hoisted.asked.length = 0;
  hoisted.refuse.clear();
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("useDecisionEdgeCandidates", () => {
  it("asks for the decision and the trimmed text, and says so while there is no answer yet", async () => {
    render(1, " 台帳 ");
    expect(shown()).toBe("none yet");
    await settle();
    expect(shown()).toBe("102");
    expect(hoisted.asked).toEqual([{ decisionId: 1, text: "台帳" }]);
  });

  it("keeps the last answer while the next text is out, but not across decisions", async () => {
    render(2, "");
    await settle();
    render(2, "a");
    expect(shown()).toBe("200");
    await settle();
    expect(shown()).toBe("201");

    render(3, "a");
    expect(shown()).toBe("none yet");
    await settle();
    expect(shown()).toBe("301");
  });

  it("hands back a failed read, and drops the answer to the text before it", async () => {
    hoisted.refuse.add("b");
    render(4, "");
    await settle();
    render(4, "b");
    await settle();
    expect(shown()).toBe("none yet / Error: core refused");
  });

  it("reads again after a decision changes outside this window", async () => {
    render(5, "");
    await settle();
    act(() => invalidateScopes(new Set(["decisions"])));
    await settle();
    expect(hoisted.asked).toHaveLength(2);
  });
});
