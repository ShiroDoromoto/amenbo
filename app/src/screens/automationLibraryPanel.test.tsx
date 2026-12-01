// @vitest-environment jsdom
// The library in the build screen's panel (`AMB-T-5360`).
//
// What these guard: **both reaches are offered, each under its own head**; **the box narrows by what
// the name and the note say, and a group with nothing left is not drawn at all**; **a row opens in
// place with what it receives and its ways out, the error one included**, and the press that places
// it, and that
// press **puts the action in on the line pressed**; **a refusal
// is drawn and leaves the panel standing**, rather than closing on a placement that did not happen;
// and **making one here is the list's last row, named after what was typed**, and is handed back to
// the screen with that name, which opens the dialog.
//
// And the built-ins (`AMB-D-964`): **they come third under their own head, and not at all while the
// build carries none**; **a picked one shows what it does, and declares it the way an action of one's
// own does**; and **placing one names it by
// its key** through the built-in's own doors, on a line or after a way out; **the one that splits by
// an axis asks which first**, offering only an axis a task holds one value of, opens with that axis's
// values as its ways out, and is not placed until one is picked; **the one that splits by its input is
// made, not placed** (`AMB-D-1234`): it asks for a name, makes an action of it in this project's
// library, and opens that action's row with the press that places it.
//
// And a role started by a trigger (`AMB-D-1127`): **what is picked for its start is put on as its start**
// through the role's own doors, an action of one's own and a built-in alike, and **the built-in that
// takes a task is not offered there either** (`AMB-D-1132`).
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AutomationActionCardDto, AutomationBuiltinDto, DimensionDto } from "../bindings/bindings";

const hoisted = vi.hoisted(() => ({
  actions: [] as AutomationActionCardDto[],
  detail: null as unknown,
  builtins: [] as AutomationBuiltinDto[],
  insert: vi.fn((..._args: unknown[]) => Promise.resolve([] as number[])),
  insertBuiltin: vi.fn((..._args: unknown[]) => Promise.resolve()),
  insertAtExit: vi.fn((..._args: unknown[]) => Promise.resolve([] as number[])),
  insertBuiltinAtExit: vi.fn((..._args: unknown[]) => Promise.resolve()),
  startAt: vi.fn((..._args: unknown[]) => Promise.resolve()),
  startAtBuiltin: vi.fn((..._args: unknown[]) => Promise.resolve()),
  dimensions: [] as DimensionDto[],
  makeSplit: vi.fn((..._args: unknown[]) => Promise.resolve()),
}));

vi.mock("../core/automations", () => ({
  useAutomationActions: () => hoisted.actions,
  // What an opened row reads.
  useAutomationAction: () => hoisted.detail,
  insertAutomationAction: hoisted.insert,
  useAutomationBuiltins: () => hoisted.builtins,
  insertAutomationBuiltin: hoisted.insertBuiltin,
  insertAutomationActionAtExit: hoisted.insertAtExit,
  insertAutomationBuiltinAtExit: hoisted.insertBuiltinAtExit,
  startAutomationRoleAt: hoisted.startAt,
  startAutomationRoleAtBuiltin: hoisted.startAtBuiltin,
  addAutomationValueSplit: hoisted.makeSplit,
}));
// The project's axes are what the built-in that splits by one offers; nothing else here reads the snapshot.
vi.mock("../core/snapshot", () => ({
  getSnapshot: () => ({ projects: [{ id: 1, dimensions: hoisted.dimensions }] }),
}));

import { t, tf } from "../core/i18n";
import { AutomationLibraryPanel, type PlaceTarget } from "./AutomationLibraryPanel";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
const placed = vi.fn();
const make = vi.fn();

function card(over: Partial<AutomationActionCardDto> & { id: number; name: string }): AutomationActionCardDto {
  return { note: "", steps: 1, global: false, usedBy: 0, unsaved: false, ...over };
}

async function render(target: PlaceTarget = { edgeId: 9 }) {
  await act(async () => {
    root.render(
      createElement(AutomationLibraryPanel, {
        target,
        projectId: 1,
        where: { box: "Take a task", exit: "taken", next: "Build it" },
        onPlaced: placed,
        onMake: make,
      }),
    );
  });
}

const rows = () => [...container.querySelectorAll(".autolib__row")].map((one) => one.textContent ?? "");
function button(label: string): HTMLButtonElement {
  const found = [...container.querySelectorAll("button")].find((b) => b.textContent?.includes(label));
  if (!found) throw new Error(`no button labelled ${label}`);
  return found;
}

/** Type into a controlled box the way React hears it — its own value tracker has to be moved. */
async function typeInto(box: HTMLInputElement, value: string) {
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(box, value);
    box.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

beforeEach(() => {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  hoisted.actions = [
    card({ id: 4, name: "Review", note: "reads the draft back" }),
    card({ id: 5, name: "Publish", global: true, usedBy: 2 }),
  ];
  hoisted.detail = null;
  hoisted.insert.mockClear();
  hoisted.insert.mockResolvedValue([]);
  placed.mockClear();
  make.mockClear();
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("where the pick goes", () => {
  it("draws the box before it, the way out it hangs on, a dashed here and the box after it, rather than a sentence", async () => {
    await render();
    const where = container.querySelector(".wheremark")!;
    expect([...where.querySelectorAll(".wheremark__box")].map((one) => one.textContent)).toEqual([
      "Take a task",
      "Build it",
    ]);
    expect(where.querySelector(".actport--exit")?.textContent).toBe("taken");
    expect(where.querySelector(".wheremark__here")?.textContent).toBe(t("auto.lib.here"));
  });
});

describe("the library in the panel", () => {
  it("lists this project's and the device's under their own heads", async () => {
    await render();
    const heads = [...container.querySelectorAll(".autolib__head")].map((one) => one.textContent);
    expect(heads).toEqual([t("auto.actions.reachProject"), t("auto.actions.reachGlobal")]);
    const groups = [...container.querySelectorAll(".autolib__group")];
    expect(groups[0]!.textContent).toContain("Review");
    expect(groups[1]!.textContent).toContain("Publish");
  });

  it("marks an action whose draft holds changes not saved, beside the version saved last", async () => {
    hoisted.actions = [
      card({ id: 4, name: "Review", saved: { version: 2, savedAt: "2026-10-01T00:00:00Z" }, unsaved: true }),
      card({ id: 5, name: "Publish", global: true }),
    ];
    await render();
    const marks = [...container.querySelectorAll(".autolib__row")].map(
      (one) => one.querySelector(".savedmark")?.textContent ?? null,
    );
    expect(marks).toEqual([tf("auto.saved.listVersion", { version: 2 }) + t("auto.saved.listUnsaved"), null]);
  });

  it("narrows by what the name and the note say, and leaves out a group with nothing left", async () => {
    await render();
    await typeInto(container.querySelector<HTMLInputElement>("input")!, "draft");
    expect(rows().some((one) => one.includes("Review"))).toBe(true);
    expect(rows().some((one) => one.includes("Publish"))).toBe(false);
    const heads = [...container.querySelectorAll(".autolib__head")].map((one) => one.textContent);
    expect(heads).toEqual([t("auto.actions.reachProject")]);
  });

  it("leaves only the row that makes one when nothing matches", async () => {
    await render();
    await typeInto(container.querySelector<HTMLInputElement>("input")!, "nowhere");
    expect(container.querySelectorAll(".autolib__group")).toHaveLength(0);
    expect(container.querySelector(".autolib__make")?.textContent).toBe(
      tf("auto.lib.makeNamed", { name: "nowhere" }),
    );
  });

  it("opens a row with what it receives and its ways out, the error one last", async () => {
    hoisted.detail = {
      id: 4,
      name: "Review",
      note: "reads the draft back",
      global: false,
      usedBy: 0,
      inputs: [{ name: "worktree", kind: "file", required: true }],
      settings: [{ name: "depth", kind: "text", required: false }],
      exits: [
        { id: 1, name: "passed", outputs: [] },
        { id: 2, name: "*", outputs: [] },
      ],
    };
    await render();
    await act(async () => { button("Review").click(); });
    const picked = container.querySelector(".autolib__picked")!;
    const keys = [...picked.querySelectorAll(".actdecl__key")].map((one) => one.textContent);
    expect(keys).toEqual([t("auto.pic.actionIn"), t("auto.step.exits")]);
    expect(picked.textContent).toContain("worktree");
    expect(picked.textContent).not.toContain("depth");
    const exits = [...picked.querySelectorAll(".actport--exit, .actport--error")].map((one) => one.textContent);
    expect(exits).toEqual(["passed", t("auto.pic.errorExit")]);
  });

  it("puts the picked action in on the line it was opened from", async () => {
    await render({ edgeId: 9 });
    await act(async () => { button("Review").click(); });
    await act(async () => { button(t("auto.pic.placeDo")).click(); });
    expect(hoisted.insert).toHaveBeenCalledWith(9, 4);
    expect(placed).toHaveBeenCalledTimes(1);
  });

  it("puts the picked action on after the way out it was opened from, when that says nothing yet (AMB-D-1003)", async () => {
    await render({ fromId: 3, exitName: "taken" });
    await act(async () => { button("Review").click(); });
    await act(async () => { button(t("auto.pic.placeDo")).click(); });
    expect(hoisted.insertAtExit).toHaveBeenCalledWith({ boxId: 3, exitName: "taken" }, 4);
    expect(hoisted.insert).not.toHaveBeenCalled();
    expect(placed).toHaveBeenCalledTimes(1);
  });

  it("hands on what core put on beside the pick, so the picture can mark it (AMB-T-5797)", async () => {
    hoisted.insertAtExit.mockResolvedValueOnce([12]);
    await render({ fromId: 3, exitName: "taken" });
    await act(async () => { button("Review").click(); });
    await act(async () => { button(t("auto.pic.placeDo")).click(); });
    expect(placed).toHaveBeenCalledWith([12]);
  });

  it("draws a refusal and stays open", async () => {
    hoisted.insert.mockRejectedValue({ code: "invalid", message_en: "that line is gone" });
    await render();
    await act(async () => { button("Review").click(); });
    await act(async () => { button(t("auto.pic.placeDo")).click(); });
    expect(container.textContent).toContain("that line is gone");
    expect(placed).not.toHaveBeenCalled();
  });

  it("hands making one back to the screen", async () => {
    await render();
    await act(async () => { button(t("auto.lib.makeNew")).click(); });
    expect(make).toHaveBeenCalledWith("");
  });

  it("hands the name typed along with it", async () => {
    await render();
    await typeInto(container.querySelector<HTMLInputElement>("input")!, " Lint ");
    await act(async () => { button(tf("auto.lib.makeNamed", { name: "Lint" })).click(); });
    expect(make).toHaveBeenCalledWith("Lint");
  });
});

describe("the built-ins in the panel", () => {
  const take: AutomationBuiltinDto = {
    key: "task_take",
    name: "Take a task",
    does: "reserves the first task the filter finds",
    steps: [],
    halts: [],
    settings: [{ name: "filter", kind: "taskfilter", required: true }],
    inputs: [],
    exits: [{ name: "taken", outputs: [{ name: "task", kind: "task_take", required: true }] }, { name: "完了", outputs: [] }],
    usedBy: 1,
    startsARoleOnly: false,
  };

  beforeEach(() => {
    hoisted.builtins = [take];
    hoisted.insertBuiltin.mockClear();
  });
  afterEach(() => {
    hoisted.builtins = [];
  });

  it("come third, under their own head", async () => {
    await render();
    const heads = [...container.querySelectorAll(".autolib__head")].map((one) => one.textContent);
    expect(heads).toEqual([
      t("auto.actions.reachProject"),
      t("auto.actions.reachGlobal"),
      t("auto.actions.reachBuiltin"),
    ]);
    expect([...container.querySelectorAll(".autolib__group")][2]!.textContent).toContain("Take a task");
  });

  it("have no head while the build carries none", async () => {
    hoisted.builtins = [];
    await render();
    const heads = [...container.querySelectorAll(".autolib__head")].map((one) => one.textContent);
    expect(heads).not.toContain(t("auto.actions.reachBuiltin"));
  });

  it("leave out the one kept to where a role starts, on a line, after a way out and as a role's start alike", async () => {
    const kept: AutomationBuiltinDto = { ...take, key: "take_task", name: "Start a role", startsARoleOnly: true };
    hoisted.builtins = [kept, take];
    for (const target of [{ edgeId: 9 }, { fromId: 3, exitName: "taken" }, { roleStart: 2 }]) {
      await render(target);
      expect(rows().some((row) => row.includes("Take a task"))).toBe(true);
      expect(rows().some((row) => row.includes("Start a role"))).toBe(false);
      await typeInto(container.querySelector<HTMLInputElement>("input")!, "Start");
      expect(rows().some((row) => row.includes("Start a role"))).toBe(false);
      await typeInto(container.querySelector<HTMLInputElement>("input")!, "");
    }
  });

  it("have no head when the only one there is is kept to where a role starts", async () => {
    hoisted.builtins = [{ ...take, startsARoleOnly: true }];
    await render();
    const heads = [...container.querySelectorAll(".autolib__head")].map((one) => one.textContent);
    expect(heads).not.toContain(t("auto.actions.reachBuiltin"));
  });

  it("show what a picked one does, and declare it the way an action of one's own does", async () => {
    await render();
    await act(async () => { button("Take a task").click(); });
    const picked = container.querySelector(".autolib__picked")!;
    expect(picked.textContent).toContain("reserves the first task the filter finds");
    const keys = [...picked.querySelectorAll(".actdecl__key")].map((one) => one.textContent);
    expect(keys).toEqual([t("auto.pic.actionIn"), t("auto.step.exits")]);
    const exits = [...picked.querySelectorAll(".actport--exit, .actport--error")].map((one) => one.textContent);
    expect(exits).toEqual(["takentask", "完了", t("auto.pic.errorExit")]);
  });

  it("put one in on the line by its key", async () => {
    await render({ edgeId: 9 });
    await act(async () => { button("Take a task").click(); });
    await act(async () => { button(t("auto.pic.placeDo")).click(); });
    expect(hoisted.insertBuiltin).toHaveBeenCalledWith(9, "task_take", null);
    expect(hoisted.insert).not.toHaveBeenCalled();
    expect(placed).toHaveBeenCalledTimes(1);
  });

  it("put one on after a way out that says nothing yet, by its key", async () => {
    await render({ fromId: 3, exitName: "taken" });
    await act(async () => { button("Take a task").click(); });
    await act(async () => { button(t("auto.pic.placeDo")).click(); });
    expect(hoisted.insertBuiltinAtExit).toHaveBeenCalledWith({ boxId: 3, exitName: "taken" }, "task_take", null);
    expect(hoisted.insertBuiltin).not.toHaveBeenCalled();
  });

  it("put one on as the start of a role started by a trigger, by its key, and mark nothing as put on for the reader", async () => {
    hoisted.startAtBuiltin.mockClear();
    placed.mockClear();
    await render({ roleStart: 2 });
    await act(async () => { button("Take a task").click(); });
    await act(async () => { button(t("auto.pic.placeDo")).click(); });
    expect(hoisted.startAtBuiltin).toHaveBeenCalledWith(2, "task_take", null);
    expect(hoisted.insertBuiltin).not.toHaveBeenCalled();
    expect(placed).toHaveBeenCalledWith([]);
  });
});

describe("a role started by a trigger's start", () => {
  it("is where the pick goes, with nothing before it", async () => {
    await act(async () => {
      root.render(
        createElement(AutomationLibraryPanel, {
          target: { roleStart: 2 },
          projectId: 1,
          where: null,
          onPlaced: placed,
          onMake: make,
        }),
      );
    });
    const where = container.querySelector(".wheremark")!;
    expect(where.querySelectorAll(".wheremark__box")).toHaveLength(0);
    expect(where.querySelector(".wheremark__here")?.textContent).toBe(t("auto.lib.here"));
  });

  it("puts the picked action on as the role's start", async () => {
    hoisted.startAt.mockClear();
    await render({ roleStart: 2 });
    await act(async () => { button("Review").click(); });
    await act(async () => { button(t("auto.pic.placeDo")).click(); });
    expect(hoisted.startAt).toHaveBeenCalledWith(2, 4);
    expect(hoisted.insert).not.toHaveBeenCalled();
    expect(placed).toHaveBeenCalledWith([]);
  });

  it("draws core's refusal and stays open", async () => {
    hoisted.startAt.mockRejectedValueOnce({ code: "invalid", message_en: "role 'Bob' starts by a task" });
    await render({ roleStart: 2 });
    await act(async () => { button("Review").click(); });
    await act(async () => { button(t("auto.pic.placeDo")).click(); });
    expect(container.textContent).toContain("role 'Bob' starts by a task");
    expect(placed).not.toHaveBeenCalled();
  });
});

describe("the built-in that splits by an axis", () => {
  const split: AutomationBuiltinDto = {
    key: "split_by_dim",
    name: "Split by a classification",
    does: "sends the task down the way out named by its value",
    steps: [],
    halts: [],
    settings: [],
    inputs: [],
    exits: [{ name: "分類なし", outputs: [] }],
    usedBy: 0,
    startsARoleOnly: false,
  };
  const axis = (over: Partial<DimensionDto> & { id: number; name: string }): DimensionDto => ({
    notes: "",
    cardinality: "single",
    role: "none",
    ordered: false,
    showOnCard: false,
    required: false,
    sequential: false,
    appliesTo: "task",
    values: [],
    ...over,
  });
  const value = (id: number, name: string) =>
    ({ id, name }) as unknown as DimensionDto["values"][number];

  beforeEach(() => {
    hoisted.builtins = [split];
    hoisted.dimensions = [
      axis({ id: 3, name: "Role", values: [value(1, "Engineer"), value(2, "Designer")] }),
      axis({ id: 4, name: "Labels", cardinality: "multi" }),
      axis({ id: 5, name: "Kind of decision", appliesTo: "decision" }),
    ];
    hoisted.insertBuiltin.mockClear();
  });
  afterEach(() => {
    hoisted.builtins = [];
    hoisted.dimensions = [];
  });

  const axisPicker = () =>
    [...container.querySelectorAll<HTMLSelectElement>("select")].find(
      (one) => one.getAttribute("aria-label") === t("auto.lib.splitAxis"),
    )!;

  it("offers only an axis a task holds one value of, and is not placed until one is picked", async () => {
    await render();
    await act(async () => { button("Split by a classification").click(); });
    expect([...axisPicker().options].map((o) => o.textContent)).toEqual(["—", "Role"]);
    expect(button(t("auto.pic.placeDo")).disabled).toBe(true);
  });

  it("opens with the axis's values as its ways out, and places the one for that axis", async () => {
    await render();
    await act(async () => { button("Split by a classification").click(); });
    await act(async () => {
      axisPicker().value = "3";
      axisPicker().dispatchEvent(new Event("change", { bubbles: true }));
    });
    const picked = container.querySelector(".autolib__picked")!;
    const exits = [...picked.querySelectorAll(".actport--exit, .actport--error")].map((one) => one.textContent);
    expect(exits).toEqual(["Engineer", "Designer", t("auto.bi.splitByDim.unsorted"), t("auto.pic.errorExit")]);
    await act(async () => { button(t("auto.pic.placeDo")).click(); });
    expect(hoisted.insertBuiltin).toHaveBeenCalledWith(9, "split_by_dim", 3);
  });

  it("says so where there is no axis to split by", async () => {
    hoisted.dimensions = [];
    await render();
    await act(async () => { button("Split by a classification").click(); });
    expect(container.querySelector(".autolib__picked")!.textContent).toContain(t("auto.lib.splitNoAxis"));
  });
});

describe("the built-in that splits by its input", () => {
  const split: AutomationBuiltinDto = {
    key: "split_by_value",
    name: "Branch on input",
    does: "leaves by the way out named as the value",
    steps: [],
    halts: [],
    settings: [],
    inputs: [{ name: "Value", kind: "value", required: false }],
    exits: [{ name: "当てはまらない", outputs: [] }],
    usedBy: 0,
    startsARoleOnly: false,
  };

  beforeEach(() => {
    hoisted.builtins = [split];
    hoisted.makeSplit.mockClear();
    hoisted.insertBuiltin.mockClear();
  });
  afterEach(() => {
    hoisted.builtins = [];
  });

  const nameBox = () =>
    container.querySelector<HTMLInputElement>(`input[aria-label="${t("auto.split.makeName")}"]`)!;

  it("asks for a name and makes an action of it in this project, rather than placing it", async () => {
    await render();
    await act(async () => { button("Branch on input").click(); });
    expect(() => button(t("auto.pic.placeDo"))).toThrow();
    expect(button(t("auto.split.make")).disabled).toBe(true);
    await typeInto(nameBox(), "  Verdict ");
    await act(async () => { button(t("auto.split.make")).click(); });
    expect(hoisted.makeSplit).toHaveBeenCalledWith("Verdict", 1);
    expect(hoisted.insertBuiltin).not.toHaveBeenCalled();
  });

  it("opens the action made, with the press that places it", async () => {
    await render();
    await act(async () => { button("Branch on input").click(); });
    await typeInto(nameBox(), "Verdict");
    await act(async () => { button(t("auto.split.make")).click(); });
    hoisted.actions = [...hoisted.actions, card({ id: 7, name: "Verdict" })];
    await render();
    const opened = [...container.querySelectorAll(".autolib__row")].find((one) => one.textContent?.includes("Verdict"))!;
    expect(opened.getAttribute("aria-expanded")).toBe("true");
    await act(async () => { button(t("auto.pic.placeDo")).click(); });
    expect(hoisted.insert).toHaveBeenCalledWith(9, 7);
  });
});
