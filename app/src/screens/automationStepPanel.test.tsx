// @vitest-environment jsdom
// What the panel draws for the pressed spot and what each control writes (`AMB-T-5256`,
// `AMB-T-5282`, `AMB-T-5374`). The reads and the write doors are stubbed; every field, its control and
// what it sends run for real.
//
// What these guard: **nothing pressed says so** rather than drawing an empty form; **only what is
// this spot's own is written here** (`AMB-D-954`) — the answer to a setting, the wire into an input,
// what happens after each way out, and **who carries out each step** (`AMB-D-960`) —
// while **what the action declares and what its steps carry are read, not written**: no box to
// rename, no prompt, nothing to declare;
// **the action is named with the press that goes to where it is built**, and an empty one says so;
// **a setting is answered by the control its kind takes**, a task filter on rows rather than in a
// filter expression; **an input is filled from a list of what fits**; **the error way out is always
// the last line of the ways out**; and **a refusal lands on the panel** rather than in the console.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  AutomationActionDetailDto,
  AutomationDetailDto,
  AutomationPlacementDto,
  DimensionDto,
} from "../bindings/bindings";

const hoisted = vi.hoisted(() => ({
  action: null as AutomationActionDetailDto | null,
  answerCfg: vi.fn(),
  chooseAgent: vi.fn(),
  setWire: vi.fn(),
  clearWire: vi.fn(),
  setVersion: vi.fn(),
  addEdge: vi.fn(),
  editEdge: vi.fn(),
  removeEdge: vi.fn(),
  removePlacement: vi.fn(),
  dimensions: [] as DimensionDto[],
  folders: [] as { path: string }[],
  picked: null as string | null,
}));

vi.mock("../core/automations", () => ({
  useAutomationAction: () => hoisted.action,
  answerAutomationCfg: hoisted.answerCfg,
  chooseAutomationAgent: hoisted.chooseAgent,
  setAutomationWire: hoisted.setWire,
  clearAutomationWire: hoisted.clearWire,
  setAutomationPlacementVersion: hoisted.setVersion,
  addAutomationEdge: hoisted.addEdge,
  editAutomationEdge: hoisted.editEdge,
  removeAutomationEdge: hoisted.removeEdge,
  removeAutomationPlacement: hoisted.removePlacement,
}));
// Taking a spot off asks first, and what the machine would put up is not this test's business.
vi.mock("../core/dialog", () => ({ confirmDialog: () => Promise.resolve(true) }));
// The folder dialog: what the machine would hand back is this test's to say.
vi.mock("../core/mutations", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../core/mutations")>()),
  pickFolder: () => Promise.resolve(hoisted.picked),
}));
vi.mock("../core/boundFolders", () => ({
  useBoundFolders: (projectId: number | null) => {
    const all = projectId === null ? [] : hoisted.folders;
    return { all, live: all, answered: true };
  },
}));
// The project's axes, which the settings that classify a task offer; none unless a test gives some.
vi.mock("../core/snapshot", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../core/snapshot")>()),
  getSnapshot: () => ({ projects: [{ id: 1, dimensions: hoisted.dimensions }] }),
}));
// The machine's own answers. `inTauri` is false in this environment, so neither probe is made and
// what the panel draws is the spot's own value plus whatever these would have added.
vi.mock("../core/ipc", () => ({ invoke: () => Promise.resolve(null) }));

import { t, tf, tn } from "../core/i18n";
import { AutomationStepPanel } from "./AutomationStepPanel";
import { choiceKey } from "./automationWires";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

/** The action standing at a spot, flattened onto it the way the door hands it over. */
function spot(over: Partial<AutomationPlacementDto> = {}): AutomationPlacementDto {
  return {
    id: 1,
    name: "Take the next task",
    actionId: 4, global: false,
    stepId: 11,
    prompt: "take one",
    interactive: false,
    reportToTask: false,
    showHistory: true,
    showNotes: true,
    showDecisions: true,
    showComments: true,
    exits: [{ id: 10, name: "完了", outputs: [] }, { id: 11, name: "*", outputs: [] }],
    inputs: [],
    settings: [],
    steps: [],
    ...over,
  };
}

function detail(over: Partial<AutomationDetailDto> = {}): AutomationDetailDto {
  return {
    id: 7,
    projectId: 1,
    name: "Morning round",
    notes: "",
    archived: false,
    triggers: [],
    roles: [],
    placements: [spot()],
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

type Props = Parameters<typeof AutomationStepPanel>[0];

/** The library action standing at the spot, as its own screen reads it. */
function action(over: Partial<AutomationActionDetailDto> = {}): AutomationActionDetailDto {
  return {
    id: 4,
    name: "Take the next task",
    note: "Takes one task off the list",
    global: false,
    usedBy: 2,
    steps: [],
    edges: [],
    wires: [],
    exits: [],
    inputs: [],
    settings: [],
    heldBy: [],
    oneAtATime: false,
    placedOn: [],
    unsaved: false,
    saveBlocks: [],
    ...over,
  };
}

/** The screen's two callbacks are its business, so a test that is not about them passes neither. */
async function render(
  props: Omit<Props, "onRemoved" | "onOpenAction"> & {
    onRemoved?: () => void;
    onOpenAction?: (id: number) => void;
  },
) {
  await act(async () => {
    root.render(
      createElement(AutomationStepPanel, {
        onRemoved: () => undefined,
        onOpenAction: () => undefined,
        ...props,
      }),
    );
  });
}

const selects = () => [...container.querySelectorAll<HTMLSelectElement>("select")];

/** Type into a controlled box the way React hears it — its own value tracker has to be moved. */
async function typeInto(box: HTMLInputElement, value: string) {
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    setter.call(box, value);
    box.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
const boxes = () => [...container.querySelectorAll<HTMLInputElement>("input")];

/** The pulldown that says what happens after one way out, found by the way out it hangs on. */
const nextFor = (exit: string) =>
  [...container.querySelectorAll<HTMLSelectElement>("select")].find(
    (one) => one.getAttribute("aria-label") === exit,
  )!;

/** Pick a value on a pulldown the way a reader does. */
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
  hoisted.action = action();
  for (const one of [hoisted.answerCfg, hoisted.setWire, hoisted.clearWire, hoisted.setVersion,
    hoisted.addEdge, hoisted.editEdge, hoisted.removeEdge, hoisted.removePlacement]) one.mockReset();
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("the panel of one spot", () => {
  it("says so while nothing is pressed", async () => {
    await render({ automation: detail(), placementId: null });
    expect(container.textContent).toContain(t("auto.step.none"));
    expect(selects()).toHaveLength(0);
  });




  /// What the action declares and what its steps carry are written on its own screen, where a rewrite
  /// reaches every placement of it — so none of them is a control here.
  it("reads what the action declares and what its steps carry, and writes none of it", async () => {
    const one = detail({
      placements: [
        spot({
          exits: [{ id: 10, name: "got one", outputs: [{ name: "task", kind: "task_take", required: true }] }, { id: 11, name: "*", outputs: [] }],
          inputs: [{ name: "note", kind: "value", required: true }],
          settings: [{ name: "depth", kind: "choice", required: false, options: '["quick"]' }],
        }),
      ],
    });
    await render({ automation: one, placementId: 1 });
    expect(container.querySelector("textarea")).toBeNull();
    expect(container.querySelector(".autostep__declare")).toBeNull();
    // The names are drawn as words, not in boxes to rewrite.
    expect(boxes().some((one) => one.value === "got one" || one.value === "Take the next task")).toBe(false);
    expect(container.textContent).toContain("got one");
    expect(container.textContent).toContain("task");
    expect(container.textContent).toContain("note");
    expect(container.textContent).toContain("depth");
  });

  /// Who carries a step out is this spot's own (`AMB-D-960`): one row per step of the action, the
  /// agent first and then its model, and the empty agent is nobody chosen.
  it("chooses who carries out each step of the action here", async () => {
    const chosen = detail({
      placements: [
        spot({
          steps: [
            { stepId: 11, name: "取る", interactive: false, script: false, builtin: false, cleanRoom: false, agent: "claude-code", model: "opus" },
            { stepId: 12, name: "見直す", interactive: false, script: false, builtin: false, cleanRoom: false },
          ],
        }),
      ],
    });
    await render({ automation: chosen, placementId: 1 });
    expect(container.textContent).toContain(t("auto.place.agents"));
    const agentOf = (step: string) =>
      selects().find((one) => one.getAttribute("aria-label") === tf("auto.place.agentOf", { step }))!;
    const modelOf = (step: string) =>
      selects().find((one) => one.getAttribute("aria-label") === tf("auto.place.modelOf", { step }))!;
    expect(agentOf("取る").value).toBe("claude-code");
    expect(modelOf("取る").value).toBe("opus");
    expect(agentOf("見直す").value).toBe("");
    expect(modelOf("見直す").disabled).toBe(true);

    await pick(modelOf("取る"), "");
    expect(hoisted.chooseAgent).toHaveBeenCalledWith(1, 11, "claude-code", null);
    await pick(agentOf("取る"), "");
    expect(hoisted.chooseAgent).toHaveBeenCalledWith(1, 11, null, null);
  });

  /// What is changed where is told by the card's shape (`AMB-T-5521`): nothing on it takes a value,
  /// and its one press goes to where the action is written.
  it("names the action with its reach, how many use it, and a press to where it is built", async () => {
    const opened = vi.fn();
    await render({ automation: detail(), placementId: 1, onOpenAction: opened });
    const card = container.querySelector(".autoplace__action")!;
    expect(card.textContent).toContain("Take the next task");
    expect(card.textContent).toContain(t("auto.actions.reachProject"));
    expect(card.textContent).toContain(tn("auto.actions.usedBy", 2));
    expect(card.querySelectorAll("input, select, textarea")).toHaveLength(0);
    expect(card.querySelectorAll("button")).toHaveLength(1);
    const press = [...container.querySelectorAll<HTMLButtonElement>("button")].find(
      (one) => one.textContent?.startsWith(t("auto.place.open")),
    )!;
    await act(async () => press.click());
    expect(opened).toHaveBeenCalledWith(4);
  });

  it("says the version the spot stands on and the newest, and moves it onto the newest", async () => {
    await render({ automation: detail({ placements: [spot({ version: 2, latestVersion: 3 })] }), placementId: 1 });
    const card = container.querySelector(".autoplace__action")!;
    expect(card.textContent).toContain(tf("auto.place.version", { version: 2 }));
    expect(card.textContent).toContain(tf("auto.place.versionNewest", { version: 3 }));
    const press = [...container.querySelectorAll<HTMLButtonElement>("button")].find(
      (one) => one.textContent === tf("auto.place.versionSet", { version: 3 }),
    )!;
    await act(async () => press.click());
    expect(hoisted.setVersion).toHaveBeenCalledWith(1, 3);
  });

  it("offers no move to a spot on the newest version, nor to a built-in", async () => {
    const pressFor = () =>
      [...container.querySelectorAll("button")].find((one) => one.textContent === tf("auto.place.versionSet", { version: 3 }));
    await render({ automation: detail({ placements: [spot({ version: 3, latestVersion: 3 })] }), placementId: 1 });
    expect(container.querySelector(".autoplace__action")!.textContent).toContain(t("auto.place.versionLatest"));
    expect(pressFor()).toBeUndefined();
    await render({
      automation: detail({ placements: [spot({ builtin: "take_task", version: 2, latestVersion: 3 })] }),
      placementId: 1,
    });
    expect(pressFor()).toBeUndefined();
  });

  it("says an action with nothing in it cannot be started until it is built", async () => {
    await render({ automation: detail(), placementId: 1 });
    expect(container.textContent).toContain(t("auto.place.empty"));
    hoisted.action = action({
      steps: [{ id: 11, name: "claim", prompt: "take", interactive: false, reportToTask: false, showHistory: true, showNotes: true, showDecisions: true, showComments: true, exits: [], inputs: [] } as unknown as AutomationActionDetailDto["steps"][number]],
    });
    await render({ automation: detail(), placementId: 1 });
    expect(container.textContent).not.toContain(t("auto.place.empty"));
  });

  it("answers a task filter on rows, and writes the object naming each part", async () => {
    const one = detail({
      placements: [spot({ settings: [{ name: "which", kind: "taskfilter", required: true }] })],
    });
    await render({ automation: one, placementId: 1 });
    const chip = [...container.querySelectorAll<HTMLButtonElement>(".autostep__chip")].find(
      (b) => b.textContent === t("filter.opt.assignee.meAi"),
    )!;
    await act(async () => {
      chip.click();
    });
    // The answer is the placement's, so one action placed twice is not answered for both.
    expect(hoisted.answerCfg).toHaveBeenCalledWith(1, "which", '{"assignee":["me-ai"]}');
  });

  it("answers where the built-in that fetches looks: a form from its three, and the place in a box", async () => {
    // Drawn from the settings core declares for it (`AMB-D-970`) — nothing here knows the built-in.
    const one = detail({
      placements: [
        spot({
          builtin: "fetch",
          settings: [
            { name: "形式", kind: "choice", required: true, options: '["URL","ファイルパス","コマンド"]' },
            { name: "見に行く先", kind: "text", required: true },
          ],
        }),
      ],
    });
    await render({ automation: one, placementId: 1 });
    const form = selects().find((s) => s.getAttribute("aria-label") === t("auto.bi.fetch.form"))!;
    expect([...form.options].map((o) => o.textContent)).toEqual([
      "—",
      t("auto.bi.fetch.url"),
      t("auto.bi.fetch.filePath"),
      t("auto.bi.fetch.command"),
    ]);
    await pick(form, "コマンド");
    // What is written is the store's word, whatever language the list was drawn in.
    expect(hoisted.answerCfg).toHaveBeenCalledWith(1, "形式", '"コマンド"');

    const target = boxes().find((b) => b.getAttribute("aria-label") === t("auto.bi.fetch.target"))!;
    await typeInto(target, "gh issue list --label triage");
    await act(async () => {
      target.dispatchEvent(new FocusEvent("focusout", { bubbles: true }));
    });
    expect(hoisted.answerCfg).toHaveBeenCalledWith(1, "見に行く先", '"gh issue list --label triage"');
  });

  describe("the built-in that files a task", () => {
    const axis = (over: Partial<DimensionDto> & { id: number; name: string }): DimensionDto => ({
      notes: "",
      cardinality: "single",
      role: "none",
      ordered: false,
      showOnCard: false,
      required: false,
      sequential: false, appliesTo: "task",
      values: [],
      ...over,
    });
    const value = (id: number, name: string, closed = false) =>
      ({ id, name, closed }) as unknown as DimensionDto["values"][number];
    const makeTask = (classified?: string) =>
      detail({
        placements: [
          spot({
            builtin: "make_task",
            settings: [
              { name: "分類", kind: "text", required: false, value: classified },
              { name: "AI に選ばせる軸", kind: "text", required: false },
              { name: "依存させる既存のタスク", kind: "text", required: false },
              { name: "リンクする決定", kind: "text", required: false },
              { name: "作業フォルダ", kind: "folder", required: false },
            ],
          }),
        ],
      });

    beforeEach(() => {
      hoisted.dimensions = [
        axis({ id: 3, name: "職能", values: [value(1, "実装"), value(2, "設計"), value(9, "旧", true)] }),
        axis({ id: 4, name: "ラベル", cardinality: "multi", values: [value(5, "急ぎ")] }),
        axis({ id: 6, name: "決定の種類", appliesTo: "decision", values: [value(7, "方針")] }),
      ];
      hoisted.folders = [{ path: "/work/app" }, { path: "/work/site" }];
    });
    afterEach(() => {
      hoisted.dimensions = [];
      hoisted.folders = [];
    });

    const chip = (label: string) =>
      [...container.querySelectorAll<HTMLButtonElement>(".autostep__chip")].filter((b) => b.textContent === label);

    it("classifies on a row per axis a task is filed under, offering no closed value, one line a value", async () => {
      await render({ automation: makeTask('"職能=実装"'), placementId: 1 });
      expect(chip("旧")).toHaveLength(0);
      expect(chip("方針")).toHaveLength(0);
      await act(async () => {
        chip("設計")[0]!.click();
      });
      // One value on an axis that holds one: the press takes the other's place.
      expect(hoisted.answerCfg).toHaveBeenCalledWith(1, "分類", JSON.stringify("職能=設計"));
      await act(async () => {
        chip("急ぎ")[0]!.click();
      });
      expect(hoisted.answerCfg).toHaveBeenCalledWith(1, "分類", JSON.stringify("職能=実装\nラベル=急ぎ"));
    });

    it("offers the AI only the axes the classification leaves open", async () => {
      await render({ automation: makeTask('"職能=実装"'), placementId: 1 });
      // The axis classified is drawn once, as the classification's row name, and not as an axis to press.
      expect(chip("職能")).toHaveLength(0);
      await act(async () => {
        chip("ラベル")[0]!.click();
      });
      expect(hoisted.answerCfg).toHaveBeenCalledWith(1, "AI に選ばせる軸", JSON.stringify("ラベル"));
    });

    it("gives the box for tasks a task's number as its example, and the box for decisions a decision's (AMB-T-5674)", async () => {
      await render({ automation: makeTask(), placementId: 1 });
      const boxes = [...container.querySelectorAll<HTMLTextAreaElement>("textarea")];
      expect(boxes.map((box) => box.placeholder)).toEqual([
        t("auto.step.oneALine"),
        t("auto.step.oneADecisionALine"),
      ]);
    });

    it("takes tasks one a line, and picks the folder from the project's own", async () => {
      await render({ automation: makeTask(), placementId: 1 });
      const box = container.querySelector<HTMLTextAreaElement>("textarea")!;
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
        setter.call(box, "AMB-T-12\n\n 34 ");
        box.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () => {
        box.dispatchEvent(new FocusEvent("focusout", { bubbles: true }));
      });
      expect(hoisted.answerCfg).toHaveBeenCalledWith(1, "依存させる既存のタスク", JSON.stringify("AMB-T-12\n34"));

      const folder = selects().find((s) => s.getAttribute("aria-label") === t("auto.bi.makeTask.folder"))!;
      expect([...folder.options].map((o) => o.textContent)).toEqual(["—", "/work/app", "/work/site"]);
      await pick(folder, "/work/site");
      expect(hoisted.answerCfg).toHaveBeenCalledWith(1, "作業フォルダ", JSON.stringify("/work/site"));
    });

    it("picks a folder anywhere on the machine with the press beside it, and a cancelled one writes nothing (AMB-T-5801)", async () => {
      const saveTo = detail({
        placements: [spot({ settings: [{ name: "保存先", kind: "folder", required: false }] })],
      });
      const press = () => [...container.querySelectorAll<HTMLButtonElement>(".autostep__folder .btn")];
      for (const own of [[{ path: "/work/app" }], []]) {
        hoisted.folders = own;
        hoisted.answerCfg.mockClear();
        await render({ automation: saveTo, placementId: 1 });
        expect(press().map((b) => b.textContent)).toEqual([t("auto.step.pickFolder")]);
        hoisted.picked = null;
        await act(async () => {
          press()[0]!.click();
        });
        expect(hoisted.answerCfg).not.toHaveBeenCalled();
        hoisted.picked = "/elsewhere/out";
        await act(async () => {
          press()[0]!.click();
        });
        expect(hoisted.answerCfg).toHaveBeenCalledWith(1, "保存先", JSON.stringify("/elsewhere/out"));
      }
      hoisted.picked = null;
    });

    it("offers no folder elsewhere for the folder a filed task is set in, which the launch check takes only from the project", async () => {
      await render({ automation: makeTask(), placementId: 1 });
      expect(container.querySelector(".autostep__folder select")).not.toBeNull();
      expect(container.querySelectorAll(".autostep__folder .btn")).toHaveLength(0);
    });
  });

  it("says the order as a sentence, and writes it beside the parts it orders", async () => {
    // The order has no label of its own: it is the end of the sentence the rows begin (`AMB-T-5412`).
    const one = detail({
      placements: [spot({
        settings: [{ name: "which", kind: "taskfilter", required: true, value: '{"status":["todo"]}' }],
      })],
    });
    await render({ automation: one, placementId: 1 });
    const list = container.querySelector<HTMLSelectElement>(".autostep__rows select")!;
    // An answer that names no order is taken highest priority first, and the list says so.
    expect(list.value).toBe("priority");
    expect(list.disabled).toBe(false);
    expect(list.closest(".autostep__row")?.textContent).toContain(t("auto.step.sort.priority"));
    await act(async () => {
      list.value = "due";
      list.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(hoisted.answerCfg).toHaveBeenCalledWith(1, "which", '{"status":["todo"],"sort":"due"}');
  });

  it("holds the order back while no row is pressed, there being nothing to order", async () => {
    const one = detail({
      placements: [spot({ settings: [{ name: "which", kind: "taskfilter", required: true }] })],
    });
    await render({ automation: one, placementId: 1 });
    expect(container.querySelector<HTMLSelectElement>(".autostep__rows select")!.disabled).toBe(true);
  });

  it("fills an input from what fits, and empties it back to nothing reaching it", async () => {
    const one = detail({
      placements: [
        spot({ id: 1, exits: [{ id: 10, name: "完了", outputs: [{ name: "note", kind: "value", required: true }] }] }),
        spot({
          id: 2,
          name: "work",
          actionId: 5,
          stepId: 12,
          inputs: [{ name: "note", kind: "value", required: true }],
        }),
      ],
      wires: [
        { id: 3, fromId: 1, fromPortName: "note", toId: 2, toPortName: "note" },
      ],
    });
    await render({ automation: one, placementId: 2 });
    const wire = selects().find((s) => [...s.options].some((o) => o.textContent?.includes("note")))!;
    await act(async () => {
      wire.value = "";
      wire.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(hoisted.clearWire).toHaveBeenCalledWith(3);
  });

  it("marks a required input fed only from the spot's own way out, as the picture marks its box (AMB-T-5671)", async () => {
    // The walk starts where the role's round starts, as core's launch check does.
    const looped = (fromId: number) =>
      detail({
        roles: [{ id: 10, name: "Research", headcount: 1, startsBy: "task", entryPlacementId: 1, passes: [] }],
        placements: [
          spot({ id: 1, exits: [{ id: 10, name: "完了", outputs: [{ name: "note", kind: "value", required: true }] }] }),
          spot({
            id: 2,
            name: "work",
            actionId: 5,
            stepId: 12,
            inputs: [{ name: "note", kind: "value", required: true }],
            exits: [{ id: 20, name: "完了", outputs: [{ name: "note", kind: "value", required: true }] }],
          }),
        ],
        edges: [{ id: 1, fromId: 1, exitName: "完了", ends: "go", toId: 2 }],
        wires: [{ id: 3, fromId, fromExitName: "完了", fromPortName: "note", toId: 2, toPortName: "note" }],
      } as Partial<AutomationDetailDto>);
    await render({ automation: looped(2), placementId: 2 });
    expect(container.querySelector(".autostep__unfed")).not.toBeNull();
    await render({ automation: looped(1), placementId: 2 });
    expect(container.querySelector(".autostep__unfed")).toBeNull();
  });

  /// The wait's time input wins over the length its settings add up to (`AMB-D-1234`): the panel says
  /// which of the two the wait goes by, as the input is or is not handed anything, and what the input
  /// takes — the time an error way out hands on among what fits it.
  it("says the wait goes by its time input where one is handed in, and by its settings where none is", async () => {
    const waiting = (wired: boolean) =>
      detail({
        placements: [
          spot({
            id: 1,
            name: "work",
            exits: [
              { id: 10, name: "完了", outputs: [] },
              { id: 11, name: "*", outputs: [{ name: "時刻", kind: "value", required: false, fills: "time" }] },
            ],
          }),
          spot({
            id: 2,
            name: "待つ",
            builtin: "wait",
            actionId: 6,
            stepId: 12,
            version: 2,
            latestVersion: 2,
            inputs: [{ name: "時刻", kind: "value", required: false }],
            exits: [{ id: 20, name: "完了", outputs: [] }, { id: 21, name: "*", outputs: [] }],
          }),
        ],
        edges: [{ id: 1, fromId: 1, exitName: "*", ends: "go", toId: 2 }],
        wires: wired
          ? [{ id: 3, fromId: 1, fromExitName: "*", fromPortName: "時刻", toId: 2, toPortName: "時刻" }]
          : [],
      } as Partial<AutomationDetailDto>);
    const name = t("auto.bi.wait.time");
    const said = () => container.querySelector("[data-wait]");

    await render({ automation: waiting(false), placementId: 2 });
    expect(said()?.getAttribute("data-wait")).toBe("length");
    expect(said()?.textContent).toBe(tf("auto.step.waitByLength", { name }));
    expect(container.textContent).toContain(t("auto.step.waitTimeHint"));
    const input = selects().find((one) => one.getAttribute("aria-label") === name)!;
    expect([...input.options].map((one) => one.value)).toContain(choiceKey(1, "*", "時刻"));

    await render({ automation: waiting(true), placementId: 2 });
    expect(said()?.getAttribute("data-wait")).toBe("time");
    expect(said()?.textContent).toBe(tf("auto.step.waitByTime", { name }));
  });

  /// A placement on the first version has no time input, and a built-in is never moved onto a newer
  /// version: the panel says it waits for its settings, and that a time is waited for by placing it anew.
  it("says a wait on its first version has no time input and waits for its settings", async () => {
    await render({
      automation: detail({
        placements: [spot({ name: "待つ", builtin: "wait", actionId: 6, version: 1, latestVersion: 2, inputs: [] })],
      }),
      placementId: 1,
    });
    const said = container.querySelector("[data-wait]");
    expect(said?.getAttribute("data-wait")).toBe("length");
    expect(said?.textContent).toBe(tf("auto.step.waitNoTime", { action: t("auto.bi.wait.name") }));
    expect(container.textContent).not.toContain(t("auto.step.waitTimeHint"));
  });

  it("says nothing of a time over any spot but the wait", async () => {
    await render({ automation: detail(), placementId: 1 });
    expect(container.querySelector("[data-wait]")).toBeNull();
  });

  /// A family the action declares none of is left off, rather than drawn with a line saying so.
  it("draws no section for inputs or settings the action does not declare", async () => {
    await render({ automation: detail(), placementId: 1 });
    const titles = [...container.querySelectorAll(".autosec__head")].map((one) => one.textContent);
    expect(titles).not.toContain(t("auto.step.inputs"));
    expect(titles).not.toContain(t("auto.step.cfg"));
    expect(titles).toContain(t("auto.step.exits"));
  });

  /// "way out → where to", and a way out with nothing said after it is picked out by colour. The
  /// error one has an answer when nothing is said, so it never is.
  it("marks a way out nothing is said after, and never the error one", async () => {
    await render({ automation: detail(), placementId: 1 });
    expect(nextFor("完了").className).toContain("autostep__unset");
    expect(nextFor(t("auto.pic.errorExit")).className).not.toContain("autostep__unset");
    const said = detail({
      edges: [{ id: 5, fromId: 1, exitName: "完了", ends: "done" }],
    });
    await render({ automation: said, placementId: 1 });
    expect(nextFor("完了").className).not.toContain("autostep__unset");
  });

  /// A way out of "split by a classification" left without a line is how a value is not taken, which
  /// stops neither a save nor a launch (`AMB-D-1140`) — so it is not picked out as one to fill in.
  it("never marks a way out of split by a classification nothing is said after", async () => {
    const split = (builtin?: string) => detail({
      placements: [
        spot({
          builtin,
          exits: [
            { id: 10, name: "Engineer", outputs: [] },
            { id: 11, name: "Designer", outputs: [] },
            { id: 12, name: "*", outputs: [] },
          ],
        }),
      ],
      edges: [{ id: 5, fromId: 1, exitName: "Engineer", ends: "done" }],
    });
    await render({ automation: split(), placementId: 1 });
    expect(nextFor("Designer").className).toContain("autostep__unset");
    await render({ automation: split("split_by_dim"), placementId: 1 });
    expect(nextFor("Designer").className).not.toContain("autostep__unset");
    expect(nextFor("Engineer").className).not.toContain("autostep__unset");
  });

  it("offers the next action under a way out nothing is said after, and never under the error one (AMB-D-1003)", async () => {
    const placeNext = vi.fn();
    const offers = () =>
      [...container.querySelectorAll<HTMLButtonElement>("button")].filter(
        (one) => one.textContent === t("auto.step.placeNext"),
      );
    await render({ automation: detail(), placementId: 1, onPlaceNext: placeNext });
    expect(offers()).toHaveLength(1);
    await act(async () => offers()[0].click());
    expect(placeNext).toHaveBeenCalledWith("完了");

    const said = detail({ edges: [{ id: 5, fromId: 1, exitName: "完了", ends: "done" }] });
    await render({ automation: said, placementId: 1, onPlaceNext: placeNext });
    expect(offers()).toHaveLength(0);
  });

  it("draws the error way out last, and offers neither a rename nor a delete on it", async () => {
    await render({ automation: detail(), placementId: 1 });
    const ways = [...container.querySelectorAll(".autostep__exits li")];
    expect(ways).toHaveLength(2);
    expect(ways[0]!.textContent).toContain("完了");
    expect(ways[1]!.className).toContain("autostep__exiterr");
    expect(ways[1]!.textContent).toContain(t("auto.pic.errorExit"));
    // It takes an edge like any other way out — what it does not take is a rename or a delete.
    expect(ways[1]!.querySelectorAll("input, button")).toHaveLength(0);
    expect(nextFor(t("auto.pic.errorExit"))).toBeDefined();
  });

  /// No spot is where a whole run starts, so every one can be taken off — the first
  /// one placed too.
  it("offers to take off any spot, the first one placed among them", async () => {
    const automation = detail({ placements: [spot(), spot({ id: 2, name: "Do it" })] });
    const presses = () => [...container.querySelectorAll("button")].map((one) => one.textContent);
    await render({ automation, placementId: 1 });
    expect(presses()).toContain(t("auto.step.placementRemove"));
    await render({ automation, placementId: 2 });
    expect(presses()).toContain(t("auto.step.placementRemove"));
  });

  /// One way out decides one thing, so the row writes the one edge on it: adding where nothing was
  /// said, changing the one that is there, and taking it away for "nothing said yet".
  it("says what happens after a way out, changes it, and takes it back", async () => {
    await render({ automation: detail(), placementId: 1 });
    await pick(nextFor("完了"), "done");
    expect(hoisted.addEdge).toHaveBeenCalledWith(
      "automation",
      { boxId: 1, exitName: "完了" },
      { ends: "done" },
    );

    const said = detail({
      placements: [spot(), spot({ id: 2, name: "Do it" })],
      edges: [{ id: 8, fromId: 1, exitName: "完了", ends: "done" }],
    });
    await render({ automation: said, placementId: 1 });
    await pick(nextFor("完了"), "go:2");
    expect(hoisted.editEdge).toHaveBeenCalledWith(8, { ends: "go", to: 2 });

    await render({ automation: said, placementId: 1 });
    await pick(nextFor("完了"), "");
    expect(hoisted.removeEdge).toHaveBeenCalledWith(8);
  });

  /// The boxes are offered as the picture numbers them, under the heading of what picking one does,
  /// and the one this way out leaves is not among them. A line back up the picture says so.
  it("offers the other spots numbered as the picture draws them, and says which go back", async () => {
    const three = detail({
      placements: [spot(), spot({ id: 2, name: "Do it" }), spot({ id: 3, name: "Check it" })],
      edges: [
        { id: 8, fromId: 1, exitName: "完了", ends: "go", toId: 2 },
        { id: 9, fromId: 2, exitName: "完了", ends: "go", toId: 3 },
      ],
    });
    await render({ automation: three, placementId: 2 });
    const next = nextFor("完了");
    const groups = [...next.querySelectorAll("optgroup")].map((one) => one.label);
    expect(groups).toEqual([t("auto.step.nextGroupPlacement"), t("auto.step.nextGroupEnd")]);
    const offered = [...next.querySelectorAll("optgroup")[0]!.querySelectorAll("option")].map(
      (one) => one.textContent,
    );
    expect(offered).toEqual([
      t("auto.step.nextGoBack").replace("{name}", "1. Take the next task"),
      t("auto.step.nextGo").replace("{name}", "3. Check it"),
    ]);
  });

  /// The limit caps a loop, so it is drawn on a line that goes back within one task and nowhere
  /// else: a line on down is taken once, and an edge that closes the task or stops the run carries
  /// none, which core refuses.
  it("writes the limit of a line that goes back, and draws none on one that goes on", async () => {
    const two = [spot({ exits: [{ id: 10, name: "完了", outputs: [] }] }), spot({ id: 2, name: "Do it" })];
    const looping = detail({
      placements: two,
      edges: [
        { id: 7, fromId: 1, exitName: "完了", ends: "go", toId: 2 },
        { id: 8, fromId: 2, exitName: "完了", ends: "go", toId: 1, maxTimes: 10 },
      ],
    });
    await render({ automation: looping, placementId: 2 });
    const limit = boxes().find((b) => b.type === "number")!;
    expect(limit.value).toBe("10");
    await typeInto(limit, "");
    await act(async () => limit.dispatchEvent(new FocusEvent("focusout", { bubbles: true })));
    expect(hoisted.editEdge).toHaveBeenCalledWith(8, { maxTimes: null });

    // Core writes the standing limit on every line that goes on to a box, the ones going on down too.
    await render({
      automation: detail({ ...looping, edges: [{ ...looping.edges[0]!, maxTimes: 10 }] }),
      placementId: 1,
    });
    expect(boxes().some((b) => b.type === "number")).toBe(false);

    await render({
      automation: detail({ edges: [{ id: 8, fromId: 1, exitName: "完了", ends: "done" }] }),
      placementId: 1,
    });
    expect(boxes().some((b) => b.type === "number")).toBe(false);
  });

  /// Going back to the spot that takes a task starts the next task rather than trying this one
  /// again, so there is no loop to cap there.
  it("draws no limit on a line back to the spot that takes the next task", async () => {
    const taking = spot({
      exits: [{ id: 10, name: "完了", outputs: [{ name: "task", kind: "task_take", required: true }] }],
    });
    await render({
      automation: detail({
        placements: [taking, spot({ id: 2, name: "Do it" })],
        edges: [
          { id: 7, fromId: 1, exitName: "完了", ends: "go", toId: 2 },
          { id: 8, fromId: 2, exitName: "完了", ends: "go", toId: 1 },
        ],
      }),
      placementId: 2,
    });
    expect(boxes().some((b) => b.type === "number")).toBe(false);
  });

  /// The panel is drawn from the spot, so the screen has to be told to stop showing it — and what
  /// stays behind is the library action, which outlives any one picture.
  it("takes the spot off and tells the screen there is nothing left to draw", async () => {
    const onRemoved = vi.fn();
    await render({ automation: detail(), placementId: 1, onRemoved });
    const press = [...container.querySelectorAll<HTMLButtonElement>("button")].find(
      (one) => one.textContent === t("auto.step.placementRemove"),
    )!;
    await act(async () => press.click());
    expect(hoisted.removePlacement).toHaveBeenCalledWith(1);
    expect(onRemoved).toHaveBeenCalled();
  });
});
