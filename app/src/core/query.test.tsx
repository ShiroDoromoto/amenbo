// @vitest-environment jsdom
// The query layer's condition of life: **an invalidation always reaches a query that has subscribers**. It must
// still hold after a key change, after moving back and forth between views, with several subscribers on one key,
// through hours of churn that overflows the LRU, and through StrictMode's double mount. Break it and an entry can
// be on screen yet counted as not live, at which point no invalidation path — an ack, a scope, a full re-read —
// ever refetches it again and the board freezes on stale data. `watchStore.test` and `changes.test` only look at
// a single wake, so they let this failure straight through.
import { act, createElement, StrictMode, useState, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  __queryCache, invalidateAllQueries, invalidateQueries, invalidateScopes, recheckSetupAgain, SCOPE_WATCHERS, useQuery,
  type QueryKey,
} from "./query";
import { ACK_WATCHERS } from "./mutations";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
let fetched: Map<string, number>; // key → how many times it was fetched; a rise is how we see an invalidation land

/** Carry "this is the nth fetch of that key" in the value, so a refetch is visible in the DOM. */
async function fetchFor(k: string): Promise<string> {
  const n = (fetched.get(k) ?? 0) + 1;
  fetched.set(k, n);
  return `${k}#${n}`;
}

function Probe({ k }: { k: string }) {
  const { data } = useQuery<string>(["probe", k], () => fetchFor(k));
  return createElement("span", { "data-k": k }, data ?? "…");
}

function render(node: ReactNode): void {
  act(() => root.render(node));
}

/** Flush the fetches' resolution and the re-renders they set off. */
async function settle(): Promise<void> {
  await act(async () => {
    await new Promise((r) => setTimeout(r, 0));
  });
}

const shown = (k: string) => container.querySelector(`[data-k="${k}"]`)?.textContent;
const count = (k: string) => fetched.get(k) ?? 0;

beforeEach(() => {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  fetched = new Map();
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("useQuery — invalidations reach queries that have subscribers", () => {
  it("a mounted query is refetched by a full invalidation and the new value appears on screen", async () => {
    render(createElement(Probe, { k: "board" }));
    await settle();
    expect(shown("board")).toBe("board#1");

    invalidateAllQueries(); // stands in for an external write reaching reconcile("gap")
    await settle();
    expect(shown("board")).toBe("board#2");
  });

  it("an unmounted query is not refetched (invalidation touches only what is live)", async () => {
    render(createElement(Probe, { k: "gone" }));
    await settle();
    render(createElement(Probe, { k: "here" }));
    await settle();

    invalidateAllQueries();
    await settle();
    expect(count("gone")).toBe(1); // not on screen, so there is no reason to refetch it
    expect(shown("here")).toBe("here#2");
  });

  it("invalidation reaches a returned-to key even after key changes and view round-trips (list ⇄ board)", async () => {
    for (const k of ["list", "board", "list", "board"]) {
      render(createElement(Probe, { k }));
      await settle();
    }
    const before = count("board");

    invalidateAllQueries();
    await settle();
    expect(count("board")).toBe(before + 1);
    expect(shown("board")).toBe(`board#${before + 1}`);
  });

  it("when several subscribe to the same key, invalidation still reaches the rest after one leaves", async () => {
    const two = createElement("div", null, createElement(Probe, { k: "shared" }), createElement(Probe, { k: "shared" }));
    render(two);
    await settle();

    render(createElement("div", null, createElement(Probe, { k: "shared" }))); // unmount one of the two
    await settle();
    const before = count("shared");

    invalidateAllQueries();
    await settle();
    expect(count("shared")).toBe(before + 1);
    expect(shown("shared")).toBe(`shared#${before + 1}`);
  });

  it("a board left on screen stays live even through long churn that overflows the LRU (how it breaks in the wild)", async () => {
    function Session({ churn }: { churn: number }) {
      return createElement(
        "div",
        null,
        createElement(Probe, { k: "board" }), // the board, which stays on screen throughout
        createElement(Probe, { k: `churn-${churn}`, key: churn }), // the surfaces that come and go (panes, typing in a filter…)
      );
    }
    // Push more keys through than the LRU holds (128), so the older entries are evicted. The board stays mounted.
    for (let i = 0; i < 160; i++) {
      render(createElement(Session, { churn: i }));
      await settle();
    }
    const before = count("board");

    invalidateAllQueries();
    await settle();
    expect(count("board")).toBe(before + 1);
    expect(shown("board")).toBe(`board#${before + 1}`);

    invalidateQueries((key: QueryKey) => key[0] === "probe"); // a targeted invalidation (the scope path) lands too
    await settle();
    expect(count("board")).toBe(before + 2);
  });

  it("stays live through StrictMode double-mounting (effects firing twice)", async () => {
    render(createElement(StrictMode, null, createElement(Probe, { k: "board" })));
    await settle();
    const before = count("board");

    invalidateAllQueries();
    await settle();
    expect(count("board")).toBeGreaterThan(before);
    expect(shown("board")).toBe(`board#${count("board")}`);
  });

  it("stays live even when the same screen remounts repeatedly (like the shell remount on a language switch)", async () => {
    function Shell({ gen }: { gen: number }) {
      return createElement("div", { key: gen }, createElement(Probe, { k: "board" })); // a new key remounts the whole subtree
    }
    for (let gen = 0; gen < 5; gen++) {
      render(createElement(Shell, { gen }));
      await settle();
    }
    const before = count("board");

    invalidateAllQueries();
    await settle();
    expect(count("board")).toBe(before + 1);
  });

  it("even after the subscription is lost, the next render re-attaches and refetches on its own (self-healing from a real-world freeze)", async () => {
    let bump = () => {};
    function Host() {
      const [n, setN] = useState(0);
      bump = () => setN(n + 1);
      return createElement(Probe, { k: "board" });
    }
    render(createElement(Host));
    await settle();
    const before = count("board");

    __queryCache.get(JSON.stringify(["probe", "board"]))!.subscribers.clear();
    invalidateAllQueries();
    await settle();
    expect(count("board")).toBe(before); // while it is detached nothing lands — the frozen board, reproduced

    act(() => bump()); // let anything re-render this tree…
    await settle();
    expect(count("board")).toBe(before + 1); // …and it re-attaches itself and refetches from the source of truth

    invalidateAllQueries(); // invalidations land again from here on: it is live once more
    await settle();
    expect(count("board")).toBe(before + 2);
  });

  it("while there are subscribers, the fetcher sees the latest props (cache is shared, fetcher is swapped)", async () => {
    function Toggle() {
      const [n, setN] = useState(0);
      const { data } = useQuery<string>(["probe", "board"], () => fetchFor(`board-${n}`));
      return createElement(
        "span",
        { "data-k": "board", onClick: () => setN(1) },
        `${data ?? "…"}`,
      );
    }
    render(createElement(Toggle));
    await settle();
    expect(count("board-0")).toBe(1);

    act(() => container.querySelector<HTMLElement>('[data-k="board"]')!.click()); // the prop (n) changes
    invalidateAllQueries();
    await settle();
    expect(count("board-1")).toBe(1); // the refetch runs the latest fetcher, not the stale closure
  });

  it("when one of two subscribers moves to another key, the key it left is refetched with the other's fetcher", async () => {
    function Mover() {
      const [k, setK] = useState("a");
      const { data } = useQuery<string>(["probe", k], () => fetchFor(k));
      return createElement("span", { "data-k": "mover", onClick: () => setK("b") }, data ?? "…");
    }
    // The one that stays subscribes first and the mover after it, so the mover's fetcher is the last one handed to "a".
    render(createElement("div", null, createElement(Probe, { k: "a" }), createElement(Mover)));
    await settle();
    expect(shown("a")).toBe("a#2");

    act(() => container.querySelector<HTMLElement>('[data-k="mover"]')!.click()); // the mover leaves "a" for "b"
    await settle();
    expect(shown("mover")).toBe("b#1");

    invalidateAllQueries();
    await settle();
    expect(shown("a")).toBe("a#3"); // "a" still holds a's data, not b's
    expect(count("b")).toBe(2); // and the invalidation fetched "b" once more, with its own key
  });
});

// A slow read and a burst of store changes: every change landing before the read settles used to start the same
// read again, and each one queued on the store behind the last, holding up every other read on the screen.
describe("revalidate — one fetch per key at a time", () => {
  let gates: Map<string, Array<{ resolve: (v: string) => void; reject: (e: unknown) => void }>>;

  /** A fetch that settles only when the test says so, carrying "the nth fetch of that key" like fetchFor. */
  function gatedFetch(k: string): Promise<string> {
    const n = (fetched.get(k) ?? 0) + 1;
    fetched.set(k, n);
    return new Promise((resolve, reject) => {
      const list = gates.get(k) ?? [];
      list.push({ resolve: () => resolve(`${k}#${n}`), reject });
      gates.set(k, list);
    });
  }

  /** Settle the oldest fetch of `k` still waiting, then flush what it sets off. */
  async function finish(k: string, how: "resolve" | "reject" = "resolve"): Promise<void> {
    const g = gates.get(k)!.shift()!;
    if (how === "resolve") g.resolve("");
    else g.reject(new Error(`${k} failed`));
    await settle();
  }

  function Gated({ k }: { k: string }) {
    const { data, error } = useQuery<string>(["gated", k], () => gatedFetch(k));
    return createElement("span", { "data-k": k }, error ? "error" : (data ?? "…"));
  }

  beforeEach(() => {
    gates = new Map();
  });

  it("invalidations that land while a fetch runs start no fetch of their own, and one fetch follows it", async () => {
    render(createElement(Gated, { k: "slow" }));
    await settle();
    expect(count("slow")).toBe(1);

    invalidateAllQueries();
    invalidateAllQueries();
    invalidateQueries((key: QueryKey) => key[0] === "gated");
    await settle();
    expect(count("slow")).toBe(1); // still only the first one, however many arrived

    await finish("slow");
    expect(count("slow")).toBe(2); // the one fetch that covers them all, started after the first settled
    expect(shown("slow")).toBe("slow#1");

    await finish("slow");
    expect(count("slow")).toBe(2);
    expect(shown("slow")).toBe("slow#2"); // the follow-up's answer is what stays on screen
  });

  it("a failed fetch still runs the follow-up an invalidation asked for", async () => {
    render(createElement(Gated, { k: "flaky" }));
    await settle();
    invalidateAllQueries();

    await finish("flaky", "reject");
    expect(count("flaky")).toBe(2);
    expect(shown("flaky")).toBe("error");

    await finish("flaky");
    expect(shown("flaky")).toBe("flaky#2");
  });

  it("without an invalidation during the fetch, nothing follows it", async () => {
    render(createElement(Gated, { k: "calm" }));
    await settle();
    await finish("calm");
    expect(count("calm")).toBe(1);
    expect(shown("calm")).toBe("calm#1");

    invalidateAllQueries(); // once idle, an invalidation fetches straight away as before
    await settle();
    expect(count("calm")).toBe(2);
  });
});

// What is mounted and off the screen keeps its subscription, and reads nothing until it is back on it.
describe("visible: false — a subscriber off the screen", () => {
  function Pane({ k, visible }: { k: string; visible: boolean }) {
    const { data } = useQuery<string>(["pane", k], () => fetchFor(k), { visible });
    return createElement("span", { "data-k": k }, data ?? "…");
  }
  /** One pane as it is drawn for real: several subscribers of the one key. */
  const pane = (k: string, visible: boolean, key = "pane") =>
    createElement("div", { key }, ...[0, 1, 2].map((i) => createElement(Pane, { key: i, k, visible })));

  it("starts no fetch for an invalidation, and one for all of them when it is back on the screen", async () => {
    render(pane("away", true));
    await settle();
    render(pane("away", false));
    await settle();
    const before = count("away");

    for (let i = 0; i < 3; i++) {
      invalidateAllQueries();
      await settle();
    }
    expect(count("away")).toBe(before);
    expect(shown("away")).toBe(`away#${before}`); // the answer it had stays up

    render(pane("away", true));
    await settle();
    expect(count("away")).toBe(before + 1);
    expect(shown("away")).toBe(`away#${before + 1}`);

    invalidateAllQueries(); // and from here on it is refetched as before
    await settle();
    expect(count("away")).toBe(before + 2);
  });

  it("starts no fetch on the way back where nothing went stale", async () => {
    render(pane("still", true));
    await settle();
    const before = count("still");
    render(pane("still", false));
    await settle();
    render(pane("still", true));
    await settle();
    expect(count("still")).toBe(before);
  });

  it("starts no fetch when it is mounted again off the screen, and one when it is back on it", async () => {
    render(pane("stepped", true, "step-1"));
    await settle();
    render(pane("stepped", false, "step-1"));
    await settle();
    const before = count("stepped");

    render(pane("stepped", false, "step-2")); // a new key takes the pane down and puts it up again
    await settle();
    expect(count("stepped")).toBe(before);
    expect(shown("stepped")).toBe(`stepped#${before}`);

    render(pane("stepped", true, "step-2"));
    await settle();
    expect(count("stepped")).toBe(before + 1);
  });

  it("fetches a first answer off the screen, and nothing after it", async () => {
    render(pane("first", false));
    await settle();
    expect(count("first")).toBe(1);
    expect(shown("first")).toBe("first#1");

    invalidateAllQueries();
    await settle();
    expect(count("first")).toBe(1);
  });

  it("is refetched as before while another subscriber of the key is on the screen", async () => {
    render(createElement("div", null, pane("both", false, "a"), pane("both", true, "b")));
    await settle();
    const before = count("both");
    invalidateAllQueries();
    await settle();
    expect(count("both")).toBe(before + 1);
  });

  it("holds the follow-up of a fetch still running as it went off the screen", async () => {
    const waiting: Array<() => void> = [];
    let started = 0;
    function Slow({ visible }: { visible: boolean }) {
      const { data } = useQuery<string>(["pane", "slow"], () => {
        const n = ++started;
        return new Promise((resolve) => { waiting.push(() => resolve(`slow#${n}`)); });
      }, { visible });
      return createElement("span", { "data-k": "slow" }, data ?? "…");
    }
    render(createElement(Slow, { visible: true }));
    await settle();
    render(createElement(Slow, { visible: false }));
    invalidateAllQueries();
    waiting.shift()!();
    await settle();
    expect(started).toBe(1);
    expect(shown("slow")).toBe("slow#1");

    render(createElement(Slow, { visible: true }));
    await settle();
    expect(started).toBe(2);
    waiting.shift()!();
    await settle();
    expect(shown("slow")).toBe("slow#2");
  });
});

// The other half of the fold in `core/changes`: a scope is only worth naming if some query listens for it.
// The two are written apart — a dataset map and a switch — so a scope added to one and not the other is a
// silent no-op: the feed folds it, nothing refetches, and the screen keeps the state it had.
describe("invalidateScopes — a scope reaches the queries drawn from it", () => {
  function KeyProbe({ qkey, k }: { qkey: QueryKey; k: string }) {
    const { data } = useQuery<string>(qkey, () => fetchFor(k));
    return createElement("span", { "data-k": k }, data ?? "…");
  }

  // What the two tabs are narrowed by classification through — the board's page and the decision list's
  // — which reach this path and no other when the writing happened outside the window: a
  // `dimension set` typed at the terminal folds to a scope here, where a value chosen on screen comes back
  // through its own ack instead. A key missing from the switch is silent — the feed folds the scope,
  // nothing refetches, and the screen goes on showing the narrowing it had.
  it("refetches the board's page and the decision page when the axes move, and each on its own side", async () => {
    // One tree, because `render` replaces what the root is showing: mounted apart, the first probe
    // would be unmounted by the second and stop being live before anything was invalidated.
    render(
      createElement(
        "div",
        null,
        createElement(KeyProbe, { qkey: ["taskPage", 1, "dim:1=11"], k: "board" }),
        createElement(KeyProbe, { qkey: ["decisionPage", 1, "dim:1=11"], k: "decs" }),
      ),
    );
    await settle();
    expect([count("board"), count("decs")]).toEqual([1, 1]);

    // A value assigned to a decision at the terminal. The board's own filings did not move.
    invalidateScopes(new Set(["decisions"]));
    await settle();
    expect([count("board"), count("decs")]).toEqual([1, 2]);

    // The axes themselves — added, renamed, deleted — fold to "tasks" whichever side carries them, so
    // this one has to reach both or one of the two keeps answering by a value that is gone.
    invalidateScopes(new Set(["tasks"]));
    await settle();
    expect([count("board"), count("decs")]).toEqual([2, 3]);
  });

  // The two notification screens are moved from the CLI and hear it only through here: a scope the feed
  // folds with no case to receive it leaves the shelf and the project's pane on what they drew.
  it("refetches the shelf of notification targets and a project's notification pane, each on its own scope", async () => {
    render(
      createElement(
        "div",
        null,
        createElement(KeyProbe, { qkey: ["notify-targets"], k: "shelf" }),
        createElement(KeyProbe, { qkey: ["project-notify", 1], k: "pane" }),
      ),
    );
    await settle();
    expect([count("shelf"), count("pane")]).toEqual([1, 1]);

    invalidateScopes(new Set(["notifyTargets"]));
    await settle();
    expect([count("shelf"), count("pane")]).toEqual([2, 1]);

    invalidateScopes(new Set(["projectNotify"]));
    await settle();
    expect([count("shelf"), count("pane")]).toEqual([2, 2]);
  });

  // `automation add` / `automation update` typed at the terminal fold to "automations". The list, the
  // definition and the launch check were refetched after a write made on screen and not after this one
  // (`AMB-T-5495`), so the list stayed as it was until "refresh to the latest" was pressed.
  it("refetches the automations list, a definition and its launch check when an automation moves", async () => {
    render(
      createElement(
        "div",
        null,
        createElement(KeyProbe, { qkey: ["automations", 1], k: "list" }),
        createElement(KeyProbe, { qkey: ["automation", 7], k: "def" }),
        createElement(KeyProbe, { qkey: ["automationLaunchCheck", 7], k: "check" }),
      ),
    );
    await settle();
    invalidateScopes(new Set(["automations"]));
    await settle();
    expect([count("list"), count("def"), count("check")]).toEqual([2, 2, 2]);
  });

  // A search on screen holds ids, not tasks, so a task that came to match — or stopped — shows only once the
  // search itself is asked again.
  it("refetches a task search when a task moves", async () => {
    render(createElement(KeyProbe, { qkey: ["taskSearch", 1, "word"], k: "found" }));
    await settle();
    invalidateScopes(new Set(["decisions"]));
    await settle();
    expect(count("found")).toBe(1);
    invalidateScopes(new Set(["tasks"]));
    await settle();
    expect(count("found")).toBe(2);
    expect(ACK_WATCHERS.taskSearch(["taskSearch", 1, "word"], new Set(["tasks"]), new Set(), new Set())).toBe(true);
  });

  // The ack's table and this one are written apart, and a namespace in the first and not the second
  // is the bug above: refetched after a write made on screen, stale after the same write from outside.
  it("watches every namespace a write ack refetches", () => {
    const missing = Object.keys(ACK_WATCHERS).filter((ns) => !(ns in SCOPE_WATCHERS));
    expect(missing).toEqual([]);
  });
});

describe("recheckSetupAgain — asks again whether to ask for setup, and nothing else", () => {
  function KeyProbe({ qkey, k }: { qkey: QueryKey; k: string }) {
    const { data } = useQuery<string>(qkey, () => fetchFor(k));
    return createElement("span", { "data-k": k }, data ?? "…");
  }

  // The store watcher calls this on every empty page of the feed, so it must not widen into the
  // Viewer's other reads or the board — that would be the full re-read an empty page is kept out of.
  it("refetches the setup-again answer only", async () => {
    render(
      createElement(
        "div",
        null,
        createElement(KeyProbe, { qkey: ["viewer-setup-again"], k: "again" }),
        createElement(KeyProbe, { qkey: ["viewer-state"], k: "state" }),
        createElement(KeyProbe, { qkey: ["viewer-pairing"], k: "pairing" }),
      ),
    );
    await settle();
    recheckSetupAgain();
    await settle();
    expect([count("again"), count("state"), count("pairing")]).toEqual([2, 1, 1]);
  });
});
