// @vitest-environment jsdom
// The roles of an automation on its build screen: the list down the "Roles" tab's left, the head of
// the picked one, its three cards and its triggers, and the table of roles on the "Whole" tab. The
// write doors are stubbed; every row, field and press runs for real.
//
// What these guard: **each row says how many its role has**, the number held where one is; **the
// picked row is marked and a press picks another**; **"+ Add a role" writes one named after where
// it goes** and says so once it is written; **the head renames the role**, a blank name going back
// to what it was, and has no press that moves it (`AMB-D-1266`); **its "⋯" redraws the icon and
// removes the role**; **the first card says how the role's round starts and switches it**
// (`AMB-D-1127`); **the second steps how many it has, written once the reader stops**
// (`AMB-D-1189`); **the third chooses the default agent and model the way a step's are**
// (`AMB-D-960`) — the empty choice clears each, and with no agent there is no model to pick — and
// counts the steps that chose for themselves, opening the table of every step's; **the triggers
// aimed at the role are listed whatever it starts by**, each opening its card, with the press that
// adds one; and **the table lists each role's start, headcount and triggers**, a press asking for
// that role.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  AutomationDetailDto,
  AutomationPlacementDto,
  AutomationRoleDto,
  AutomationTriggerDto,
} from "../bindings/bindings";

const hoisted = vi.hoisted(() => ({
  add: vi.fn(),
  edit: vi.fn(),
  remove: vi.fn(),
}));

vi.mock("../core/automations", () => ({
  addAutomationRole: hoisted.add,
  editAutomationRole: hoisted.edit,
  removeAutomationRole: hoisted.remove,
  editAutomation: () => Promise.resolve(),
  setAutomationRunLimit: () => Promise.resolve(),
}));
vi.mock("../core/dialog", () => ({ confirmDialog: () => Promise.resolve(true) }));
vi.mock("../core/boundFolders", () => ({
  useBoundFolders: () => ({ all: [], live: [], answered: true }),
}));
// `inTauri` is false here, so the machine is not asked which agents and models it has: the pulldowns
// hold the role's own values and nothing else.
vi.mock("../core/ipc", () => ({ invoke: () => Promise.resolve(null) }));

import { t, tf } from "../core/i18n";
import {
  AutomationRoleCards,
  AutomationRoleHead,
  AutomationRoleList,
  AutomationRoleTable,
  AutomationRoleTriggers,
  AutomationRoleWho,
} from "./AutomationRoles";
import { HOLD_MS, useHeldNumbers, type HeldNumbers } from "./AutomationSettings";
import { whenLine } from "./AutomationTrigger";
import { automationGraph, type PicGraph } from "./automationLayout";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

function placement(id: number, roleId: number | undefined, steps: number): AutomationPlacementDto {
  return {
    id,
    name: `Action ${id}`,
    actionId: 100 + id,
    global: false,
    roleId,
    prompt: "",
    interactive: false,
    reportToTask: false,
    showHistory: true,
    showNotes: true,
    showDecisions: true,
    showComments: true,
    exits: [],
    inputs: [],
    settings: [],
    steps: Array.from({ length: steps }, (_, n) => ({ stepId: id * 10 + n, name: `step ${n}`, interactive: false, script: false, builtin: false, cleanRoom: false })),
  };
}

const alice: AutomationRoleDto = { id: 1, name: "Alice", headcount: 1, startsBy: "task", agent: "claude-code", model: "opus", passes: [] };
const bob: AutomationRoleDto = { id: 2, name: "Bob", headcount: 1, startsBy: "task", passes: [] };

function detail(over: Partial<AutomationDetailDto> = {}): AutomationDetailDto {
  return {
    id: 7,
    projectId: 1,
    name: "Morning round",
    notes: "",
    archived: false,
    triggers: [],
    roles: [alice, bob],
    placements: [placement(1, 1, 2), placement(2, 1, 3), placement(3, 2, 1), placement(4, undefined, 4)],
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
    ...over,
  };
}

async function draw(node: ReturnType<typeof createElement>) {
  await act(async () => root.render(node));
}

const buttonNamed = (words: string) =>
  [...container.querySelectorAll<HTMLButtonElement>("button")].find((one) => one.textContent === words)!;

async function press(button: HTMLButtonElement) {
  await act(async () => button.click());
}

async function pick(control: HTMLSelectElement, value: string) {
  await act(async () => {
    control.value = value;
    control.dispatchEvent(new Event("change", { bubbles: true }));
  });
}

beforeEach(() => {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  for (const one of [hoisted.add, hoisted.edit, hoisted.remove]) {
    one.mockReset();
    one.mockResolvedValue(undefined);
  }
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

/** The numbers held, as the build screen keeps them: none, so each role shows what it holds. */
const nothingHeld = { headcount: (_roleId: number, now: number) => now };
/** No role holds changes not saved. */
const noneChanged: ReadonlySet<number> = new Set();

describe("the role list", () => {
  it("draws a row per role with how many it has, marks the picked one, and picks another", async () => {
    const picked = vi.fn();
    const automation = detail({ roles: [{ ...alice, headcount: 3 }, bob] });
    await draw(createElement(AutomationRoleList, { automation, held: nothingHeld, changed: noneChanged, pickedId: 2, onPick: picked, onAdded: () => undefined }));
    const rows = [...container.querySelectorAll<HTMLButtonElement>(".autoroles__row")];
    expect(rows.map((one) => one.querySelector(".autoroles__name")!.textContent)).toEqual(["Alice", "Bob"]);
    expect(rows.map((one) => one.querySelector(".autoroles__count")!.textContent)).toEqual([
      tf("auto.side.headcountValue", { n: 3 }),
      tf("auto.side.headcountValue", { n: 1 }),
    ]);
    expect(rows[1].getAttribute("aria-current")).toBe("true");
    expect(rows[0].hasAttribute("aria-current")).toBe(false);
    await press(rows[0]);
    expect(picked).toHaveBeenCalledWith(1);
  });

  it("shows the number held for a role, not yet written", async () => {
    const held = { headcount: (roleId: number, now: number) => (roleId === 2 ? 4 : now) };
    await draw(createElement(AutomationRoleList, { automation: detail(), held, changed: noneChanged, pickedId: 1, onPick: () => undefined, onAdded: () => undefined }));
    expect([...container.querySelectorAll(".autoroles__count")].map((one) => one.textContent)).toEqual([
      tf("auto.side.headcountValue", { n: 1 }),
      tf("auto.side.headcountValue", { n: 4 }),
    ]);
  });

  it("marks with a yellow ● each role holding changes not saved, and no other", async () => {
    await draw(createElement(AutomationRoleList, { automation: detail(), held: nothingHeld, changed: new Set([2]), pickedId: 1, onPick: () => undefined, onAdded: () => undefined }));
    const names = [...container.querySelectorAll(".autoroles__name")];
    expect(names.map((one) => one.textContent)).toEqual(["Alice", "Bob ●"]);
    expect(names[0].querySelector(".unsaveddot")).toBeNull();
    expect(names[1].querySelector(".unsaveddot")?.getAttribute("aria-label")).toBe(t("auto.saved.changed"));
  });

  it("adds a role after the ones there and says how many there were", async () => {
    const added = vi.fn();
    await draw(createElement(AutomationRoleList, { automation: detail(), held: nothingHeld, changed: noneChanged, pickedId: 1, onPick: () => undefined, onAdded: added }));
    await press(buttonNamed(t("auto.build.roleAdd")));
    expect(hoisted.add).toHaveBeenCalledWith(7, tf("auto.build.roleNew", { n: 3 }));
    expect(added).toHaveBeenCalledWith(2);
  });

  it("puts a refused add on the column", async () => {
    hoisted.add.mockRejectedValue("no room");
    const added = vi.fn();
    await draw(createElement(AutomationRoleList, { automation: detail(), held: nothingHeld, changed: noneChanged, pickedId: 1, onPick: () => undefined, onAdded: added }));
    await press(buttonNamed(t("auto.build.roleAdd")));
    expect(container.querySelector("[role=alert]")!.textContent).toContain("no room");
    expect(added).not.toHaveBeenCalled();
  });
});

describe("the picked role's head", () => {
  const head = (role: AutomationRoleDto, onRemoved = () => undefined) =>
    draw(createElement(AutomationRoleHead, { role, onRemoved }));
  const nameBox = () => container.querySelector<HTMLInputElement>(".autorole__name")!;
  /** Open the head's "⋯" and press the item named. */
  async function fromMore(words: string) {
    await press(container.querySelector<HTMLButtonElement>(`[aria-label="${t("auto.build.roleMore")}"]`)!);
    const item = [...document.body.querySelectorAll<HTMLButtonElement>(".menu__item")].find((one) => one.textContent === words);
    await press(item!);
  }

  async function typeName(value: string) {
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      setter.call(nameBox(), value);
      nameBox().dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      nameBox().dispatchEvent(new FocusEvent("focusout", { bubbles: true }));
    });
  }

  it("renames the role, and a blank name goes back to the one it had", async () => {
    await head(alice);
    expect(nameBox().value).toBe("Alice");
    await typeName("Carol");
    expect(hoisted.edit).toHaveBeenCalledWith(1, { name: "Carol" });
    hoisted.edit.mockClear();
    await typeName("  ");
    expect(hoisted.edit).not.toHaveBeenCalled();
    expect(nameBox().value).toBe("Alice");
  });

  it("has no press that moves the role: the roles stay in the order they were added", async () => {
    await head(alice);
    const bar = container.querySelector(".autorole__head")!;
    expect([...bar.querySelectorAll("button")].map((one) => one.getAttribute("aria-label"))).toEqual([
      t("auto.build.roleMore"),
    ]);
  });

  it("keeps the redraw and the remove behind its \u22ef, not on the head", async () => {
    await head(alice);
    expect(buttonNamed(t("auto.build.roleIconRedo"))).toBeUndefined();
    expect(buttonNamed(t("auto.build.roleRemove"))).toBeUndefined();
    await press(container.querySelector<HTMLButtonElement>(`[aria-label="${t("auto.build.roleMore")}"]`)!);
    expect([...document.body.querySelectorAll(".menu__item")].map((one) => one.textContent)).toEqual([
      t("auto.build.roleIconRedo"),
      t("auto.build.roleRemove"),
    ]);
  });

  it("redraws the icon by writing a new seed, a different one each press", async () => {
    await head({ ...alice, icon: "old-seed" });
    await fromMore(t("auto.build.roleIconRedo"));
    await fromMore(t("auto.build.roleIconRedo"));
    expect(hoisted.edit).toHaveBeenCalledTimes(2);
    const seeds = hoisted.edit.mock.calls.map(([id, patch]) => {
      expect(id).toBe(1);
      expect(Object.keys(patch as object)).toEqual(["icon"]);
      return (patch as { icon: string }).icon;
    });
    for (const seed of seeds) {
      expect(seed).not.toBe("");
      expect(seed).not.toBe("old-seed");
    }
    expect(seeds[0]).not.toBe(seeds[1]);
  });

  it("puts a refused redraw on the head", async () => {
    hoisted.edit.mockRejectedValue("no room");
    await head(alice);
    await fromMore(t("auto.build.roleIconRedo"));
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("no room");
  });

  it("removes the role and hands the screen back", async () => {
    const removed = vi.fn();
    await head(bob, removed);
    await fromMore(t("auto.build.roleRemove"));
    expect(hoisted.remove).toHaveBeenCalledWith(2);
    expect(removed).toHaveBeenCalled();
  });
});

/** Alice's round: one step that chose its own model, one that took the role's, and a script step. */
function carried(): { automation: AutomationDetailDto; graph: PicGraph | null } {
  const box = placement(1, 1, 0);
  box.exits = [{ id: 100, name: "完了", outputs: [] }];
  box.steps = [
    {
      stepId: 11, name: "Read", interactive: false, script: false, builtin: false, cleanRoom: false,
      carrier: { agent: "claude-code", model: "haiku", chosenAt: { kind: "step" }, agentByStep: false, modelByStep: true },
    },
    {
      stepId: 12, name: "Write", interactive: false, script: false, builtin: false, cleanRoom: false,
      carrier: { agent: "claude-code", model: "opus", chosenAt: { kind: "role", roleId: 1 }, agentByStep: false, modelByStep: false },
    },
    { stepId: 13, name: "Check", interactive: false, script: true, builtin: false, cleanRoom: false },
  ];
  const automation = detail({ roles: [{ ...alice, entryPlacementId: 1 }, bob], placements: [box] });
  return { automation, graph: automationGraph(automation, 1) };
}

/** The cards, with the numbers held kept beside them the way the build screen keeps them. */
let held: HeldNumbers;
function Cards(props: { automation: AutomationDetailDto; role: AutomationRoleDto; graph: PicGraph | null }) {
  held = useHeldNumbers(props.automation.id, props.automation);
  return createElement(AutomationRoleCards, { ...props, held });
}

describe("the picked role's cards", () => {
  /** The cards of `role`, the automation holding it in its place. */
  const cards = (
    role: AutomationRoleDto,
    automation = detail({ roles: detail().roles.map((one) => (one.id === role.id ? role : one)) }),
    graph: PicGraph | null = null,
  ) => draw(createElement(Cards, { automation, role, graph }));
  const startsBy = () => [
    ...container.querySelectorAll<HTMLButtonElement>(`[role="group"][aria-label="${t("auto.build.roleStartsBy")}"] button`),
  ];
  const stepper = (role: string) =>
    container.querySelector<HTMLElement>(`[role="group"][aria-label="${tf("auto.side.headcountOf", { role })}"]`)!;
  const stepButton = (role: string, label: string) =>
    [...stepper(role).querySelectorAll("button")].find((b) => b.getAttribute("aria-label") === label)!;

  afterEach(() => vi.useRealTimers());

  it("stand side by side: how it starts, how many it has, and its agent and model", async () => {
    await cards(alice);
    expect([...container.querySelectorAll(".autocards > .autocard > .autocard__label")].map((one) => one.textContent)).toEqual([
      t("auto.build.roleStartsBy"),
      t("auto.side.headcount"),
      t("auto.build.roleWho"),
    ]);
  });

  it("say a role started by a task starts so, and switch it to start by a trigger", async () => {
    await cards(alice);
    expect(startsBy().map((one) => [one.textContent, one.getAttribute("aria-pressed")])).toEqual([
      [t("auto.build.roleStartsTask"), "true"],
      [t("auto.build.roleStartsTrigger"), "false"],
    ]);
    await press(startsBy()[0]);
    expect(hoisted.edit).not.toHaveBeenCalled();
    await press(startsBy()[1]);
    expect(hoisted.edit).toHaveBeenCalledWith(1, { startsBy: "trigger" });
  });

  it("put core's refusal to switch on the card", async () => {
    hoisted.edit.mockRejectedValue("failed rounds are filed to role 'Alice'");
    await cards(alice);
    await press(startsBy()[1]);
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("failed rounds are filed to role 'Alice'");
  });

  it("step how many the role has between 1 and the cap, written once the reader stops", async () => {
    vi.useFakeTimers();
    await cards(alice);
    expect(stepper("Alice").querySelector("input")!.value).toBe("1");
    expect(stepButton("Alice", t("auto.side.headcountLess")).disabled).toBe(true);
    await press(stepButton("Alice", t("auto.side.headcountMore")));
    await press(stepButton("Alice", t("auto.side.headcountMore")));
    expect(stepper("Alice").querySelector("input")!.value).toBe("3");
    expect(hoisted.edit).not.toHaveBeenCalled();
    await act(async () => { vi.advanceTimersByTime(HOLD_MS); });
    expect(hoisted.edit.mock.calls).toEqual([[1, { headcount: 3 }]]);
    // Once the definition holds it, the number is no longer held, and the role's own is shown.
    await cards({ ...alice, headcount: 3 });
    expect(held.pending).toBe(false);
    await cards({ ...alice, headcount: 10 });
    expect(stepButton("Alice", t("auto.side.headcountMore")).disabled).toBe(true);
  });

  it("put a refused headcount on the card in core's words", async () => {
    hoisted.edit.mockRejectedValue("how many are in a role is from 1 to 10, not 11");
    vi.useFakeTimers();
    await cards(alice);
    await press(stepButton("Alice", t("auto.side.headcountMore")));
    await act(async () => { vi.advanceTimersByTime(HOLD_MS); });
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("from 1 to 10, not 11");
  });

  it("count the steps that chose their own agent or model, and open the table of every step's", async () => {
    const { automation, graph } = carried();
    await cards(alice, automation, graph);
    const more = container.querySelector<HTMLButtonElement>(".autocard__more")!;
    expect(more.textContent).toBe(`${tf("auto.build.roleOverrides", { n: 1 })} ›`);
    expect(more.getAttribute("aria-expanded")).toBe("false");
    expect(container.querySelector(".autocarriers")).toBeNull();
    await press(more);
    expect(more.getAttribute("aria-expanded")).toBe("true");
    expect([...container.querySelectorAll(".autocarriers tbody tr")]).toHaveLength(2);
    await press(more);
    expect(container.querySelector(".autocarriers")).toBeNull();
  });
});

describe("the picked role's agent and model", () => {
  const who = (role: AutomationRoleDto) =>
    draw(createElement(AutomationRoleWho, { automation: detail(), role, overrides: 0, open: false, onToggle: () => undefined }));
  const agentOf = (id: number) => container.querySelector<HTMLSelectElement>(`#role-agent-${id}`);
  const modelOf = (id: number) => container.querySelector<HTMLSelectElement>(`#role-model-${id}`)!;
  const now = () => container.querySelector<HTMLButtonElement>(".autorole__whonow")!;

  it("write both out whole on one line, and open the pulldowns only when pressed", async () => {
    await who(alice);
    expect(now().textContent).toBe("claude-code ／ opus");
    expect(now().getAttribute("aria-expanded")).toBe("false");
    expect(agentOf(1)).toBeNull();
    await press(now());
    expect(now().getAttribute("aria-expanded")).toBe("true");
    expect(agentOf(1)).not.toBeNull();
    await press(now());
    expect(agentOf(1)).toBeNull();
  });

  it("chooses the default agent and model the way a step's are", async () => {
    await who(alice);
    expect(container.textContent).toContain(t("auto.build.roleWho"));
    await press(now());
    expect(agentOf(1)!.getAttribute("aria-label")).toBe(t("auto.build.roleAgent"));
    expect(modelOf(1).getAttribute("aria-label")).toBe(t("auto.build.roleModel"));
    expect(agentOf(1)!.parentElement).toBe(modelOf(1).parentElement);
    expect(agentOf(1)!.value).toBe("claude-code");
    expect(modelOf(1).value).toBe("opus");
    await pick(modelOf(1), "");
    expect(hoisted.edit).toHaveBeenCalledWith(1, { model: null });
    await pick(agentOf(1)!, "");
    expect(hoisted.edit).toHaveBeenCalledWith(1, { agent: null });
  });

  it("offers no model while no agent is chosen, and names both defaults", async () => {
    await who(bob);
    expect(now().textContent).toBe(`${t("auto.place.agentNone")} ／ ${t("auto.step.modelDefault")}`);
    await press(now());
    expect(agentOf(2)!.value).toBe("");
    expect(agentOf(2)!.selectedOptions[0]!.textContent).toBe(t("auto.place.agentNone"));
    expect(modelOf(2).selectedOptions[0]!.textContent).toBe(t("auto.step.modelDefault"));
    expect(modelOf(2).disabled).toBe(true);
  });
});

describe("the triggers aimed at the picked role", () => {
  const daily: AutomationTriggerDto = {
    id: 5,
    enabled: true,
    name: "毎朝の在庫確認",
    roleId: 2,
    when: { kind: "every", minutes: 1440 },
    task: { kind: "fixed", title: "", notes: "" },
    values: [],
    nextAt: "2026-11-07T00:00:00Z",
  };
  const watch: AutomationTriggerDto = { ...daily, id: 6, name: "", when: { kind: "script" } };
  const elsewhere: AutomationTriggerDto = { ...daily, id: 7, name: "Alice's", roleId: 1 };
  const triggers = (role: AutomationRoleDto, opened = vi.fn(), added = vi.fn()) =>
    draw(
      createElement(AutomationRoleTriggers, {
        automation: detail({ triggers: [daily, watch, elsewhere] }),
        role,
        onOpen: opened,
        onAdd: added,
      }),
    );

  it("are each named, and open their card", async () => {
    const opened = vi.fn();
    await triggers({ ...bob, startsBy: "trigger" }, opened);
    expect(container.textContent).toContain(t("auto.side.trigger"));
    const aimed = [...container.querySelectorAll<HTMLButtonElement>(".autorole__trigger")];
    const roles = detail().roles;
    expect(aimed.map((one) => one.textContent)).toEqual([
      tf("auto.build.roleTrigger", { name: "毎朝の在庫確認", when: whenLine(daily, roles) }),
      whenLine(watch, roles),
    ]);
    await press(aimed[1]);
    expect(opened).toHaveBeenCalledWith(watch);
  });

  it("are listed for a role started by a task too", async () => {
    await triggers(alice);
    expect([...container.querySelectorAll(".autorole__trigger")].map((one) => one.textContent)).toEqual([
      tf("auto.build.roleTrigger", { name: "Alice's", when: whenLine(elsewhere, detail().roles) }),
    ]);
  });

  it("end on the press that adds one, there with none aimed at the role", async () => {
    const added = vi.fn();
    await triggers({ ...alice, id: 9 }, vi.fn(), added);
    expect(container.querySelectorAll(".autorole__trigger")).toHaveLength(0);
    await press(buttonNamed(t("auto.side.triggerAdd")));
    expect(added).toHaveBeenCalled();
  });
});

describe("the table of roles", () => {
  const aimed: AutomationTriggerDto = {
    id: 5,
    enabled: true,
    name: "",
    roleId: 2,
    when: { kind: "script" },
    task: { kind: "fixed", title: "", notes: "" },
    values: [],
    nextAt: "2026-11-07T00:00:00Z",
  };

  it("gives each role a row: its start, how many it has, and how many triggers are aimed at it", async () => {
    const automation = detail({ roles: [alice, { ...bob, startsBy: "trigger" }], triggers: [aimed, { ...aimed, id: 6 }] });
    const held = { headcount: (roleId: number, now: number) => (roleId === 1 ? 5 : now) };
    await draw(createElement(AutomationRoleTable, { automation, held, changed: noneChanged, onOpen: () => undefined }));
    const head = container.querySelector(".autotable__row--head")!;
    expect([...head.children].map((one) => one.textContent)).toEqual([
      t("auto.build.roles"),
      t("auto.build.roleStartsBy"),
      t("auto.side.headcount"),
      t("auto.side.trigger"),
    ]);
    const rows = [...container.querySelectorAll<HTMLButtonElement>("button.autotable__row")];
    expect(rows.map((row) => [...row.children].map((one) => one.textContent))).toEqual([
      ["Alice", t("auto.build.roleStartsTask"), tf("auto.side.headcountValue", { n: 5 }), "—"],
      ["Bob", t("auto.build.roleStartsTrigger"), tf("auto.side.headcountValue", { n: 1 }), tf("auto.build.roleTriggerCount", { n: 2 })],
    ]);
  });

  it("marks with a ● each role holding changes not saved, after its name", async () => {
    await draw(createElement(AutomationRoleTable, { automation: detail(), held: nothingHeld, changed: new Set([1]), onOpen: () => undefined }));
    const rows = [...container.querySelectorAll<HTMLButtonElement>("button.autotable__row")];
    expect(rows.map((row) => row.querySelector(".autotable__name")!.textContent)).toEqual(["Alice ●", "Bob"]);
    expect(rows[0].querySelector(".unsaveddot")).not.toBeNull();
  });

  it("asks for the role of the row pressed", async () => {
    const opened = vi.fn();
    await draw(createElement(AutomationRoleTable, { automation: detail(), held: nothingHeld, changed: noneChanged, onOpen: opened }));
    await press(container.querySelectorAll<HTMLButtonElement>("button.autotable__row")[1]);
    expect(opened).toHaveBeenCalledWith(2);
  });
});
