// @vitest-environment jsdom
// What the automation holds across its roles, down the build screen's "Whole" tab. The writes are
// stubbed; every press and pulldown runs for real.
//
// What these guard: **the column holds three cards — the run limit, the ranking of the roles, then who
// failures are filed to**;
// **the run limit is "no limit" until one is set, at the headcounts added up, stepped between 1 and the
// cap and taken back to no limit**; **a number stepped moves the box on the press and is written once,
// 0.8 seconds after the last change — each change counting again; what is held is written at once when
// asked or when the column goes, dropped when asked, and kept until the definition holds it; a number
// typed out of range is told**; **who failures are filed to is required: with nobody chosen it opens on
// the pulldown, which offers the automation's roles a task starts and the person and writes the one
// picked; with one chosen it says who, and "Change" opens the pulldown**; **the classification shows a
// chip for each value chosen, and "Change" opens a row per task axis, which writes the whole
// classification one value an axis; each required axis core finds empty is said, open or not**; **a
// trigger aimed at no role is listed by when and what it files, and a press asks for its card**;
// **the ranking is a box to tick, and while it is ticked the roles in their ranking, with or without a
// run limit; the up and down chevrons and a drag each write the whole order, and nothing past either end**; and
// **a refusal is drawn in core's words**.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AutomationDetailDto, AutomationTriggerDto, DimensionDto } from "../bindings/bindings";

const hoisted = vi.hoisted(() => ({
  /** Each patch the column wrote, in order. */
  edits: [] as unknown[],
  /** What the next write is refused with, if anything. */
  refuse: null as string | null,
  /** Each trigger asked to open. */
  opened: [] as unknown[],
  /** The project's axes, as the snapshot holds them. */
  dimensions: [] as DimensionDto[],
}));

vi.mock("../core/automations", () => ({
  editAutomation: (_id: number, patch: unknown) => {
    hoisted.edits.push(patch);
    return hoisted.refuse === null ? Promise.resolve() : Promise.reject(new Error(hoisted.refuse));
  },
  editAutomationRole: (id: number, patch: unknown) => {
    hoisted.edits.push({ role: id, ...(patch as object) });
    return hoisted.refuse === null ? Promise.resolve() : Promise.reject(new Error(hoisted.refuse));
  },
  setAutomationRunLimit: (_id: number, limit: number | null) => {
    hoisted.edits.push({ runLimit: limit });
    return hoisted.refuse === null ? Promise.resolve() : Promise.reject(new Error(hoisted.refuse));
  },
  setAutomationPrioritized: (_id: number, on: boolean) => {
    hoisted.edits.push({ prioritized: on });
    return hoisted.refuse === null ? Promise.resolve() : Promise.reject(new Error(hoisted.refuse));
  },
  setAutomationPriorityOrder: (_id: number, roleIds: readonly number[]) => {
    hoisted.edits.push({ order: [...roleIds] });
    return hoisted.refuse === null ? Promise.resolve() : Promise.reject(new Error(hoisted.refuse));
  },
  addAutomationTrigger: () => Promise.resolve(),
  updateAutomationTrigger: () => Promise.resolve(),
  removeAutomationTrigger: () => Promise.resolve(),
}));
vi.mock("../core/dialog", () => ({ confirmDialog: () => Promise.resolve(false) }));
vi.mock("../core/snapshot", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../core/snapshot")>()),
  getSnapshot: () => ({ projects: [{ id: 1, dimensions: hoisted.dimensions }] }),
}));

import { statusLabel, t, tf } from "../core/i18n";
import { AutomationLooseTriggers, AutomationSettings, HOLD_MS, useHeldNumbers, type HeldNumbers } from "./AutomationSettings";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

const automation: AutomationDetailDto = {
  id: 9,
  projectId: 1,
  name: "Morning round",
  notes: "",
  archived: false,
  triggers: [],
  roles: [
    { id: 1, name: "Alice", headcount: 1, startsBy: "task", passes: [] },
    { id: 2, name: "Bob", headcount: 1, startsBy: "task", passes: [] },
  ],
  placements: [],
  edges: [],
  wires: [],
  maxHeadcount: 10,
  maxRunLimit: 100,
  prioritized: false,
  failureValues: [],
  heldBy: [],
  unsaved: false,
  unsavedRoles: [],
  unsavedWhole: false,
  saveBlocks: [],
};

const written: AutomationTriggerDto = {
  id: 31,
  enabled: true,
  name: "Top up the reviews",
  roleId: 2,
  when: { kind: "every", minutes: 30 },
  task: { kind: "fixed", title: "Look at the reviews", notes: "" },
  values: [],
  nextAt: "2026-11-07T00:00:00Z",
};

beforeEach(() => {
  hoisted.edits = [];
  hoisted.refuse = null;
  hoisted.opened = [];
  hoisted.dimensions = [];
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.useRealTimers();
});

/** The numbers held by the column drawn last, as the build screen would keep them. */
let held: HeldNumbers;

/** The column, with the numbers held kept beside it the way the build screen keeps them. */
function Column(props: Omit<Parameters<typeof AutomationSettings>[0], "held">) {
  held = useHeldNumbers(props.automation.id, props.automation);
  return createElement(AutomationSettings, { ...props, held });
}

const render = (shown: AutomationDetailDto = automation) =>
  act(async () => {
    root.render(createElement(Column, { automation: shown }));
  });

const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
const press = (b: HTMLButtonElement | undefined) => act(async () => { b!.click(); });
/** Let the time go by, with the clock faked. */
const wait = (ms: number) => act(async () => { vi.advanceTimersByTime(ms); });
const select = () => container.querySelector("select")!;
const pick = (value: string) =>
  act(async () => {
    select().value = value;
    select().dispatchEvent(new Event("change", { bubbles: true }));
  });

describe("the column", () => {
  it("holds the run limit, the ranking, then who failures are filed to, each a card of its own", async () => {
    await render();
    const cards = Array.from(container.querySelectorAll(".autoside > .autocard"));
    expect(cards).toHaveLength(3);
    expect(cards[0]!.textContent).toContain(t("auto.side.runLimit"));
    expect(cards[1]!.textContent).toContain(t("auto.side.prioritized"));
    expect(cards[2]!.textContent).toContain(t("auto.side.failuresTo"));
    // Nothing of one role: no headcount, no trigger.
    expect(container.textContent).not.toContain(t("auto.side.headcount"));
    expect(container.textContent).not.toContain(t("auto.side.triggerAdd"));
  });
});

const limitRow = () => container.querySelector<HTMLElement>(".autoside__limit")!;
const limitStepper = () =>
  limitRow().querySelector<HTMLElement>(`[role="group"][aria-label="${t("auto.side.runLimit")}"]`);
const limitInput = () => limitStepper()!.querySelector("input")!;
const limitButton = (label: string) =>
  Array.from(limitRow().querySelectorAll("button")).find(
    (b) => b.getAttribute("aria-label") === label || (b.textContent ?? "") === label,
  )!;
const more = () => press(limitButton(t("auto.side.headcountMore")));

describe("the run limit", () => {
  it("is no limit by default, and is set at the headcounts added up", async () => {
    await render({
      ...automation,
      roles: [
        { id: 1, name: "Alice", headcount: 3, startsBy: "task", passes: [] },
        { id: 2, name: "Bob", headcount: 2, startsBy: "task", passes: [] },
      ],
    });
    expect(limitRow().textContent).toContain(t("auto.side.runLimitNone"));
    expect(limitStepper()).toBeNull();
    await press(limitButton(t("auto.side.runLimitSet")));
    expect(hoisted.edits).toEqual([{ runLimit: 5 }]);
  });

  it("steps between 1 and the cap, written once the stepping stops, and goes back to no limit at once", async () => {
    vi.useFakeTimers();
    await render({ ...automation, runLimit: 1 });
    expect(limitInput().value).toBe("1");
    expect(limitButton(t("auto.side.headcountLess")).disabled).toBe(true);
    await more();
    expect(limitInput().value).toBe("2");
    expect(hoisted.edits).toEqual([]);
    await wait(HOLD_MS);
    expect(hoisted.edits).toEqual([{ runLimit: 2 }]);
    await more();
    await press(limitButton(t("auto.side.runLimitClear")));
    await wait(HOLD_MS);
    // The limit stepped and then taken back is dropped, not written after the clear.
    expect(hoisted.edits).toEqual([{ runLimit: 2 }, { runLimit: null }]);

    await render({ ...automation, runLimit: 100 });
    expect(limitButton(t("auto.side.headcountMore")).disabled).toBe(true);
  });
});

describe("a number held", () => {
  const limited = { ...automation, runLimit: 1 };

  it("is written once, 0.8 seconds after the last press, each press counting again", async () => {
    vi.useFakeTimers();
    await render(limited);
    await more();
    await wait(HOLD_MS - 100);
    await more();
    await wait(HOLD_MS - 100);
    await more();
    await wait(HOLD_MS - 1);
    expect(hoisted.edits).toEqual([]);
    await wait(1);
    expect(hoisted.edits).toEqual([{ runLimit: 4 }]);
    expect(document.activeElement).toBe(limitButton(t("auto.side.headcountMore")));
  });

  it("is kept until the definition holds it", async () => {
    vi.useFakeTimers();
    await render(limited);
    await more();
    await wait(HOLD_MS);
    // Written, and the definition not read again yet.
    expect(limitInput().value).toBe("2");
    expect(held.pending).toBe(true);
    // Held as the run limit, which is the whole automation's, and as no role's headcount.
    expect(held.holding("limit")).toBe(true);
    expect(held.holding("role:1")).toBe(false);
    await render({ ...automation, runLimit: 2 });
    expect(held.pending).toBe(false);
    expect(held.holding("limit")).toBe(false);
    expect(limitInput().value).toBe("2");
  });

  it("is written at once when asked, and not again once the wait is over", async () => {
    vi.useFakeTimers();
    await render(limited);
    await more();
    await act(() => held.flush());
    expect(hoisted.edits).toEqual([{ runLimit: 2 }]);
    await wait(HOLD_MS);
    expect(hoisted.edits).toEqual([{ runLimit: 2 }]);
  });

  it("is written when the column goes", async () => {
    vi.useFakeTimers();
    await render(limited);
    await more();
    act(() => root.unmount());
    root = createRoot(container);
    expect(hoisted.edits).toEqual([{ runLimit: 2 }]);
  });

  it("is dropped, unwritten, when asked", async () => {
    vi.useFakeTimers();
    await render(limited);
    await more();
    await act(async () => held.drop());
    await wait(HOLD_MS);
    expect(hoisted.edits).toEqual([]);
    expect(limitInput().value).toBe("1");
  });

  it("tells while a number typed out of range stands in a box", async () => {
    await render(limited);
    const input = limitInput();
    const type = (text: string) =>
      act(async () => {
        setValue.call(input, text);
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
    await act(async () => input.focus());
    await type("101");
    expect(held.refused).toBe(true);
    await type("3");
    expect(held.refused).toBe(false);
  });

  it("is drawn in core's words where its write is refused", async () => {
    hoisted.refuse = "the run limit is from 1 to 100, not 101";
    vi.useFakeTimers();
    await render(limited);
    await more();
    await wait(HOLD_MS);
    expect(container.textContent).toContain("the run limit is from 1 to 100, not 101");
  });
});

const ranked: AutomationDetailDto = {
  ...automation,
  prioritized: true,
  roles: [
    { id: 1, name: "Alice", headcount: 1, startsBy: "task", priority: 2, passes: [] },
    { id: 2, name: "Bob", headcount: 1, startsBy: "task", priority: 3, passes: [] },
    { id: 3, name: "Carol", headcount: 1, startsBy: "task", priority: 1, passes: [] },
  ],
};
const priority = () => container.querySelector<HTMLElement>(".autoside__priority")!;
const ranking = () => priority().querySelector<HTMLInputElement>('input[type="checkbox"]')!;
const rows = () => Array.from(priority().querySelectorAll<HTMLElement>(".priolist__row"));
const rowNames = () => rows().map((row) => row.querySelector(".priolist__name")!.textContent);
const step = (name: string, label: string) =>
  rows()
    .find((row) => row.querySelector(".priolist__name")!.textContent === name)!
    .querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`)!;
const pointer = (target: Element, type: string, y: number) =>
  act(async () => {
    target.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true, button: 0, clientX: 10, clientY: y }));
  });

describe("the ranking", () => {
  it("is a box to tick, with no list while it is not ticked", async () => {
    await render();
    expect(ranking().checked).toBe(false);
    expect(rows()).toHaveLength(0);
    await act(async () => { ranking().click(); });
    expect(hoisted.edits).toEqual([{ prioritized: true }]);
  });

  it("lists the roles in their ranking while ticked, with a run limit or without, and is unticked", async () => {
    for (const shown of [ranked, { ...ranked, runLimit: 2 }]) {
      await render(shown);
      expect(ranking().checked).toBe(true);
      expect(rowNames()).toEqual(["Carol", "Alice", "Bob"]);
      expect(rows().map((row) => row.querySelector(".priolist__rank")!.textContent)).toEqual(["1", "2", "3"]);
    }
    await act(async () => { ranking().click(); });
    expect(hoisted.edits).toEqual([{ prioritized: false }]);
  });

  it("moves a role one place with the up and down chevrons, writing the whole order, and not past either end", async () => {
    await render(ranked);
    await press(step("Alice", t("auto.side.priorityUp")));
    await press(step("Alice", t("auto.side.priorityDown")));
    expect(hoisted.edits).toEqual([{ order: [1, 3, 2] }, { order: [3, 2, 1] }]);
    expect(step("Carol", t("auto.side.priorityUp")).disabled).toBe(true);
    expect(step("Bob", t("auto.side.priorityDown")).disabled).toBe(true);
  });

  it("moves a role dragged onto another to its place, the ones between moving one, written on release", async () => {
    vi.stubGlobal("requestAnimationFrame", () => 1);
    vi.stubGlobal("cancelAnimationFrame", () => undefined);
    const was = document.elementFromPoint;
    try {
      await render(ranked);
      const [carol, , bob] = rows();
      bob!.getBoundingClientRect = () => ({ top: 40, height: 20, bottom: 60, left: 0, right: 100, width: 100, x: 0, y: 40, toJSON: () => ({}) });
      document.elementFromPoint = () => bob!;
      await pointer(carol!, "pointerdown", 5);
      expect(hoisted.edits).toEqual([]);
      await pointer(carol!, "pointermove", 55);
      await pointer(carol!, "pointerup", 55);
      expect(hoisted.edits).toEqual([{ order: [1, 2, 3] }]);

      // A press that never travels is no drag, and asks nothing.
      await pointer(rows()[0]!, "pointerdown", 5);
      await pointer(rows()[0]!, "pointerup", 6);
      expect(hoisted.edits).toHaveLength(1);
    } finally {
      document.elementFromPoint = was;
      vi.unstubAllGlobals();
    }
  });

  it("writes a drag released off the rows, and ends it there", async () => {
    vi.stubGlobal("requestAnimationFrame", () => 1);
    vi.stubGlobal("cancelAnimationFrame", () => undefined);
    const was = document.elementFromPoint;
    try {
      await render(ranked);
      const [carol, , bob] = rows();
      bob!.getBoundingClientRect = () => ({ top: 40, height: 20, bottom: 60, left: 0, right: 100, width: 100, x: 0, y: 40, toJSON: () => ({}) });
      document.elementFromPoint = () => bob!;
      await pointer(carol!, "pointerdown", 5);
      await pointer(carol!, "pointermove", 55);
      // Released on the page rather than on a row.
      await pointer(document.body, "pointerup", 55);
      expect(hoisted.edits).toEqual([{ order: [1, 2, 3] }]);
      expect(priority().querySelector(".priolist__row--held")).toBeNull();

      // The drag is over: a move after the release moves nothing.
      await pointer(document.body, "pointermove", 55);
      await pointer(document.body, "pointerup", 55);
      expect(hoisted.edits).toHaveLength(1);
      expect(rowNames()).toEqual(["Carol", "Alice", "Bob"]);
    } finally {
      document.elementFromPoint = was;
      vi.unstubAllGlobals();
    }
  });

  it("is drawn in core's words where its write is refused", async () => {
    hoisted.refuse = "role '9' is left out";
    await render(ranked);
    await press(step("Alice", t("auto.side.priorityUp")));
    expect(container.textContent).toContain("role '9' is left out");
  });
});

const failures = () => container.querySelector<HTMLElement>(".autoside__failures")!;
const change = () => failures().querySelector<HTMLButtonElement>(".autoside__change")!;

describe("who failures are filed to", () => {
  it("is marked required and opens on choosing one while nobody is chosen", async () => {
    await render();
    expect(failures().textContent).toContain(t("auto.side.required"));
    expect(select().value).toBe("");
    expect(Array.from(select().options).map((o) => o.textContent)).toEqual([
      t("auto.side.failuresNone"),
      tf("auto.side.failuresRole", { role: "Alice" }),
      tf("auto.side.failuresRole", { role: "Bob" }),
      t("auto.side.failuresHuman"),
    ]);
  });

  it("writes the role or the person picked", async () => {
    await render();
    await pick("role:2");
    await pick("human");
    expect(hoisted.edits).toEqual([
      { failuresTo: { kind: "role", roleId: 2 } },
      { failuresTo: { kind: "human" } },
    ]);
  });

  it("says who once one is chosen, and opens the pulldown on Change, with nobody no longer offered", async () => {
    await render({ ...automation, failuresTo: { kind: "role", roleId: 1 } });
    expect(container.querySelector("select")).toBeNull();
    expect(failures().querySelector(".autoside__who")!.textContent).toBe(tf("auto.side.failuresRole", { role: "Alice" }));
    expect(change().textContent).toBe(t("auto.side.failureChange"));
    await press(change());
    expect(select().value).toBe("role:1");
    expect(Array.from(select().options).some((o) => o.value === "")).toBe(false);
    expect(change().textContent).toBe(t("auto.side.failureDone"));
    await press(change());
    expect(container.querySelector("select")).toBeNull();
  });

  it("names the person where the person is chosen", async () => {
    await render({ ...automation, failuresTo: { kind: "human" } });
    expect(failures().querySelector(".autoside__who")!.textContent).toBe(t("auto.side.failuresHuman"));
  });

  it("offers no role a trigger starts, unless it is the one already chosen", async () => {
    const bobByTrigger = automation.roles.map((role) => (role.id === 2 ? { ...role, startsBy: "trigger" as const } : role));
    await render({ ...automation, roles: bobByTrigger });
    expect(Array.from(select().options).map((o) => o.value)).toEqual(["", "role:1", "human"]);
    await render({ ...automation, roles: bobByTrigger, failuresTo: { kind: "role", roleId: 2 } });
    expect(select().value).toBe("role:2");
  });
});

const axis = (over: Partial<DimensionDto> & Pick<DimensionDto, "id" | "name" | "values">): DimensionDto => ({
  notes: "",
  cardinality: "single",
  role: "none",
  ordered: false,
  showOnCard: false,
  required: false,
  appliesTo: "both",
  sequential: false,
  ...over,
});
const value = (id: number, name: string, closed = false) => ({ id, name, closed });

describe("the failure task's classification", () => {
  beforeEach(() => {
    hoisted.dimensions = [
      axis({ id: 3, name: "Product", required: true, values: [value(11, "Game"), value(12, "Site")] }),
      axis({ id: 4, name: "Theme", required: true, values: [value(21, "Sound"), value(22, "Art"), value(23, "Old", true)] }),
      axis({ id: 5, name: "Label", cardinality: "multi", values: [value(31, "Urgent")] }),
      axis({ id: 6, name: "Kind of decision", appliesTo: "decision", values: [value(41, "Policy")] }),
      axis({ id: 7, name: "Empty", values: [] }),
    ];
  });

  const frame = () => container.querySelector<HTMLElement>(".autoside__class")!;
  const rowNames = () => Array.from(frame().querySelectorAll(".autostep__rowname")).map((one) => one.textContent);
  const chip = (label: string) =>
    Array.from(frame().querySelectorAll<HTMLButtonElement>(".autostep__chip")).find((one) => one.textContent === label);
  const chosen = () => Array.from(frame().querySelectorAll(".autoside__chip")).map((one) => one.textContent);
  /** Drawn with the person chosen, so the card opens on what is chosen. */
  const filed = (over: Partial<AutomationDetailDto> = {}) =>
    render({ ...automation, failuresTo: { kind: "human" }, ...over });

  it("shows a chip for each value chosen, axis by axis, and no rows", async () => {
    await filed({ failureValues: [11, 23, 31] });
    expect(frame().textContent).toContain(t("auto.side.failureClass"));
    expect(chosen()).toEqual([
      tf("auto.side.failureChip", { axis: "Product", value: "Game" }),
      tf("auto.side.failureChip", { axis: "Theme", value: "Old" }),
      tf("auto.side.failureChip", { axis: "Label", value: "Urgent" }),
    ]);
    expect(frame().querySelector(".autostep__rows")).toBeNull();
  });

  it("opens a row per axis a task is classified on, the required ones marked, closed values left out", async () => {
    await filed();
    await press(change());
    const required = t("auto.side.required");
    expect(rowNames()).toEqual([`Product${required}`, `Theme${required}`, "Label"]);
    expect(chip("Old")).toBeUndefined();
    expect(chip("Game")!.getAttribute("aria-pressed")).toBe("false");
    expect(chosen()).toEqual([]);
  });

  it("presses the values chosen, and keeps a closed one chosen on its row", async () => {
    await filed({ failureValues: [11, 23] });
    await press(change());
    expect(chip("Game")!.getAttribute("aria-pressed")).toBe("true");
    expect(chip("Site")!.getAttribute("aria-pressed")).toBe("false");
    expect(chip("Old")!.getAttribute("aria-pressed")).toBe("true");
  });

  it("writes the whole classification on each press, one value an axis", async () => {
    await filed({ failureValues: [11, 31] });
    await press(change());
    await press(chip("Site"));
    await press(chip("Sound"));
    await press(chip("Game"));
    expect(hoisted.edits).toEqual([
      { failureValues: [31, 12] },
      { failureValues: [11, 31, 21] },
      { failureValues: [31] },
    ]);
  });

  it("says each required axis core finds empty, open or not, and nothing while none is", async () => {
    await filed();
    expect(failures().querySelector('[role="status"]')).toBeNull();
    const empty = (name: string) => ({
      code: "not_ready_automation_failure_axis_empty",
      message_en: `the required axis '${name}' has no value`,
      fields: { axis: name },
    });
    const said = [
      tf("auto.side.failureAxisEmpty", { axis: "Product" }),
      tf("auto.side.failureAxisEmpty", { axis: "Theme" }),
    ];
    await filed({ saveBlocks: [empty("Product"), empty("Theme")] });
    expect(Array.from(failures().querySelectorAll('[role="status"]')).map((one) => one.textContent)).toEqual(said);
    await press(change());
    expect(Array.from(failures().querySelectorAll('[role="status"]')).map((one) => one.textContent)).toEqual(said);
  });

  it("says there is no axis where the project has none a task is classified on", async () => {
    hoisted.dimensions = [axis({ id: 6, name: "Kind of decision", appliesTo: "decision", values: [value(41, "Policy")] })];
    await filed();
    await press(change());
    expect(frame().textContent).toContain(t("auto.step.noAxes"));
    expect(frame().querySelector(".autostep__chip")).toBeNull();
  });
});

const loose: AutomationTriggerDto = {
  id: 32,
  enabled: true,
  name: "Daily check",
  when: { kind: "idle" },
  condition: { filter: "status:todo", below: 3 },
  task: { kind: "file", path: "/Users/alice/next.md" },
  values: [],
  nextAt: "2026-11-07T00:00:00Z",
};

describe("the triggers aimed at no role", () => {
  const drawLoose = (shown: AutomationDetailDto) =>
    act(async () => {
      root.render(
        createElement(AutomationLooseTriggers, {
          automation: shown,
          onOpen: (trigger: AutomationTriggerDto) => hoisted.opened.push(trigger),
        }),
      );
    });
  const drawn = () => Array.from(container.querySelectorAll<HTMLButtonElement>(".autorole__trigger"));
  const said = () => drawn().map((one) => one.textContent);

  it("draw nothing while every trigger is aimed at a role", async () => {
    await drawLoose({ ...automation, triggers: [written] });
    expect(container.innerHTML).toBe("");
  });

  it("list one aimed at no role, or at one no longer there, by its name and when, as a role's card does", async () => {
    const gone = { ...written, id: 33, roleId: 9 };
    const nameless = { ...loose, id: 35, name: "  " };
    await drawLoose({ ...automation, triggers: [written, loose, gone, nameless] });
    expect(container.textContent).toContain(t("auto.build.triggersLoose"));
    const idle = `${t("auto.trigger.whenIdle")} ・ ${tf("auto.side.belowOf", { what: statusLabel("todo"), below: 3 })}`;
    expect(said()).toEqual([
      tf("auto.build.roleTrigger", { name: "Daily check", when: idle }),
      tf("auto.build.roleTrigger", { name: "Top up the reviews", when: tf("auto.side.every", { minutes: 30 }) }),
      idle,
    ]);
  });

  it("give the wait in days or hours where the minutes divide into them", async () => {
    const every = (id: number, minutes: number): AutomationTriggerDto => ({
      ...loose,
      id,
      name: "",
      when: { kind: "every", minutes },
      condition: undefined,
    });
    await drawLoose({ ...automation, triggers: [every(41, 1440), every(42, 120), every(43, 90)] });
    expect(said()).toEqual([
      tf("auto.side.everyDays", { days: 1 }),
      tf("auto.side.everyHours", { hours: 2 }),
      tf("auto.side.every", { minutes: 90 }),
    ]);
  });

  it("name what the condition counts — the filter's values and the role — or count every task", async () => {
    const counting = (id: number, condition: AutomationTriggerDto["condition"]): AutomationTriggerDto => ({
      ...loose,
      id,
      name: "",
      when: { kind: "tasks" },
      condition,
    });
    await drawLoose({
      ...automation,
      triggers: [
        counting(51, { filter: "status:todo,in_progress", roleId: 1, below: 3 }),
        counting(52, { filter: "", below: 2 }),
      ],
    });
    expect(said()).toEqual([
      tf("auto.side.belowOf", { what: `${statusLabel("todo")}/${statusLabel("in_progress")} Alice`, below: 3 }),
      tf("auto.side.below", { below: 2 }),
    ]);
  });

  it("ask for the card of the one pressed", async () => {
    await drawLoose({ ...automation, triggers: [loose, { ...loose, id: 34 }] });
    await press(drawn()[1]);
    expect(hoisted.opened).toEqual([{ ...loose, id: 34 }]);
  });
});

it("draws a refusal in core's words", async () => {
  hoisted.refuse = "role '5' belongs to another automation";
  await render();
  await pick("role:1");
  expect(container.textContent).toContain("role '5' belongs to another automation");
});
