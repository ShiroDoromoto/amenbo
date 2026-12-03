// @vitest-environment jsdom
// What the panel draws for the pressed step inside an action, and what each control writes
// (`AMB-T-5315`). The reads and the write doors are stubbed; every field, its control and what it
// sends run for real.
//
// What these guard: **nothing pressed says so** rather than drawing an empty form; **every field
// writes on the step** — the prompt and the flags are the terminal's, who carries it out is left to
// where the action is placed (`AMB-D-960`), and what it declares is the step's rather than the
// action's; **the way out says where the run goes
// next**, on the action's own picture, and choosing "nothing said" takes that line away;
// **the error way out is drawn with that pulldown and nothing else**, being carried from birth and
// neither renamed nor removed, **beside the three outputs Amenbo fills when the step fails, marked as
// Amenbo's and offered to an input further on** (`AMB-D-1234`); **the task is handed on unless its
// toggle is let up** (`AMB-D-965`); **a row to declare one more is there only after the section's add**; **the entry is
// a switch, on and held at the step it names**; **an input declared is joined to the output of the same
// name on a step before it, said with a press that takes it back** (`AMB-T-5799`); **a script step
// is written with a command, arguments and a timeout in place of the prompt, and switching back to an
// AI clears it** (`AMB-D-1016`), **showing the `input.json` and each way out's `output.json` it
// declares, each copied by its press**; **a clean room is an AI's step's switch, under which no task
// kind is offered and nothing besides the prompt can be handed**; **the files a clean room step
// reads are listed while the switch is on alone, each name and path written as the caret leaves its
// box**, **where each file output writes the path it is copied to and its extension, and MCP servers
// are added, changed and taken away**; and **deleting asks first**, taking the panel's selection
// with it.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AutomationActionDetailDto, AutomationPortDto, AutomationStepDto } from "../bindings/bindings";

const hoisted = vi.hoisted(() => ({
  editStep: vi.fn(),
  setWire: vi.fn(),
  clearWire: vi.fn(),
  addEdge: vi.fn(),
  editEdge: vi.fn(),
  removeEdge: vi.fn(),
  declareExit: vi.fn(),
  renameExit: vi.fn(),
  removeExit: vi.fn(),
  declareInput: vi.fn(),
  editInput: vi.fn(),
  removeInput: vi.fn(),
  removeStep: vi.fn(),
  setEntry: vi.fn(),
  addFile: vi.fn(),
  editFile: vi.fn(),
  removeFile: vi.fn(),
  editOutput: vi.fn(),
  addMcp: vi.fn(),
  editMcp: vi.fn(),
  removeMcp: vi.fn(),
  confirm: vi.fn(async () => true),
}));

vi.mock("../core/automations", () => ({
  editAutomationStep: hoisted.editStep,
  setAutomationWire: hoisted.setWire,
  clearAutomationWire: hoisted.clearWire,
  addAutomationEdge: hoisted.addEdge,
  editAutomationEdge: hoisted.editEdge,
  removeAutomationEdge: hoisted.removeEdge,
  declareAutomationExit: hoisted.declareExit,
  renameAutomationExit: hoisted.renameExit,
  removeAutomationExit: hoisted.removeExit,
  declareAutomationInput: hoisted.declareInput,
  editAutomationInput: hoisted.editInput,
  removeAutomationInput: hoisted.removeInput,
  removeAutomationStep: hoisted.removeStep,
  setAutomationActionEntry: hoisted.setEntry,
  addAutomationStepFile: hoisted.addFile,
  editAutomationStepFile: hoisted.editFile,
  removeAutomationStepFile: hoisted.removeFile,
  editAutomationOutput: hoisted.editOutput,
  addAutomationStepMcp: hoisted.addMcp,
  editAutomationStepMcp: hoisted.editMcp,
  removeAutomationStepMcp: hoisted.removeMcp,
}));
vi.mock("../core/dialog", () => ({ confirmDialog: hoisted.confirm }));
vi.mock("../core/boundFolders", () => ({
  useBoundFolders: () => ({ all: [], live: [], answered: true }),
}));
// The machine's own answers. `inTauri` is false here, so neither probe is made and what the panel
// draws is the step's own value.
vi.mock("../core/ipc", () => ({ invoke: () => Promise.resolve(null) }));

import { DICTIONARIES, t, tf } from "../core/i18n";
import { AutomationActionStepPanel } from "./AutomationActionStepPanel";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

function step(over: Partial<AutomationStepDto> = {}): AutomationStepDto {
  return {
    id: 11,
    name: "Take the next task",
    prompt: "take one",
    interactive: false,
    reportToTask: false,
    showHistory: true,
    showNotes: true,
    showDecisions: true,
    showComments: true,
    cleanRoom: false,
    mcp: [],
    // What core writes at birth: the unnamed way out, and the error one nobody can delete.
    exits: [{ id: 10, name: "完了", outputs: [] }, { id: 19, name: "*", outputs: [] }],
    inputs: [],
    files: [],
    ...over,
  };
}

function action(over: Partial<AutomationActionDetailDto> = {}): AutomationActionDetailDto {
  return {
    id: 4,
    name: "Take one",
    note: "",
    global: false,
    usedBy: 1,
    entryStepId: 11,
    steps: [step()],
    edges: [],
    wires: [],
    exits: [{ id: 20, name: "完了", outputs: [] }],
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

async function render(props: Parameters<typeof AutomationActionStepPanel>[0]) {
  await act(async () => {
    root.render(createElement(AutomationActionStepPanel, props));
  });
}

const selects = () => [...container.querySelectorAll<HTMLSelectElement>("select")];
const buttons = () => [...container.querySelectorAll<HTMLButtonElement>("button")];
const button = (label: string) => buttons().find((one) => one.textContent === label)!;

/** The switch a row is labelled with. */
const switchOf = (label: string) =>
  [...container.querySelectorAll<HTMLLabelElement>(".autoswitch")]
    .find((one) => one.textContent?.includes(label))!
    .querySelector("input")!;

/** The "＋ add" on the heading of one section. */
const addOf = (title: string) =>
  [...container.querySelectorAll<HTMLElement>(".autosec")]
    .find((one) => one.querySelector(".autosec__head > span")?.textContent === title)!
    .querySelector<HTMLButtonElement>(".autosec__add")!;

/** The pulldown that says what happens after one way out, in the order the ways out are drawn. */
const nextPicks = () =>
  selects().filter((one) => {
    const label = one.getAttribute("aria-label");
    return label === "完了" || label === t("auto.pic.errorExit");
  });

/** The line that declares one more of a family, found by what its empty box asks for. */
const declareLine = (what: string) =>
  [...container.querySelectorAll<HTMLDivElement>(".autostep__declare")].find(
    (one) => one.querySelector("input")!.placeholder === what,
  )!;

async function typeInto(box: HTMLInputElement | HTMLTextAreaElement, value: string) {
  const proto = box instanceof HTMLTextAreaElement ? HTMLTextAreaElement : HTMLInputElement;
  await act(async () => {
    Object.getOwnPropertyDescriptor(proto.prototype, "value")!.set!.call(box, value);
    box.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function pick(select: HTMLSelectElement, value: string) {
  await act(async () => {
    select.value = value;
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
}

beforeEach(() => {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  for (const one of Object.values(hoisted)) one.mockReset();
  hoisted.confirm.mockResolvedValue(true);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("the panel of one step", () => {
  it("says so while nothing is pressed", async () => {
    await render({ action: action(), stepId: null, onRemoved: () => undefined });
    expect(container.textContent).toContain(t("auto.act.stepNone"));
    expect(selects()).toHaveLength(0);
  });

  it("writes the prompt onto the step when the caret leaves the box", async () => {
    await render({ action: action(), stepId: 11, onRemoved: () => undefined });
    const box = container.querySelector("textarea")!;
    await typeInto(box, "take the next ready one");
    expect(hoisted.editStep).not.toHaveBeenCalled();
    await act(async () => box.dispatchEvent(new FocusEvent("focusout", { bubbles: true })));
    expect(hoisted.editStep).toHaveBeenCalledWith(11, { prompt: "take the next ready one" });
  });

  it("opens the row that declares an input only on the section's add, and declares it on the step", async () => {
    await render({ action: action(), stepId: 11, onRemoved: () => undefined });
    expect(container.querySelector(".autostep__declare")).toBeNull();
    await act(async () => addOf(t("auto.decl.inputs")).click());
    const line = declareLine(t("auto.decl.inputName"));
    await typeInto(line.querySelector("input")!, "draft");
    await act(async () => line.querySelector<HTMLButtonElement>("button")!.click());
    expect(hoisted.declareInput).toHaveBeenCalledWith("step", 11, {
      name: "draft",
      kind: "value",
    });
  });

  describe("joining an input declared to the output of the same name before it (AMB-T-5799)", () => {
    // Step 11 hands on "theme" and leads down to step 12, which declares one; step 13 stands on a
    // branch beside it and hands on a "theme" too, which a run through 12 never passes.
    function joined(): AutomationActionDetailDto {
      const handsTheme = [{ id: 0, name: "完了", outputs: [{ name: "theme", kind: "value" as const, required: false }] }];
      return action({
        steps: [
          step({ id: 11, name: "Ask for a theme", exits: handsTheme.map((one) => ({ ...one, id: 110 })) }),
          step({ id: 12, name: "Write it up" }),
          step({ id: 13, name: "Beside", exits: handsTheme.map((one) => ({ ...one, id: 130 })) }),
        ],
        edges: [{ id: 1, fromId: 11, exitName: "完了", toId: 12, ends: "go" }],
      });
    }
    async function declare(name: string, over?: AutomationActionDetailDto) {
      await render({ action: over ?? joined(), stepId: 12, onRemoved: () => undefined });
      await act(async () => addOf(t("auto.decl.inputs")).click());
      const line = declareLine(t("auto.decl.inputName"));
      await typeInto(line.querySelector("input")!, name);
      await act(async () => line.querySelector<HTMLButtonElement>("button")!.click());
    }

    it("wires it from the step a run comes to first, and says so", async () => {
      await declare("theme");
      expect(hoisted.setWire).toHaveBeenCalledWith(
        "action",
        { boxId: 11, exitName: "完了", portName: "theme" },
        { boxId: 12, portName: "theme" },
      );
      expect(container.querySelector(".autostep__joined")?.textContent).toContain(
        tf("auto.step.joined", { no: 1, step: "Ask for a theme", name: "theme" }),
      );
    });

    it("takes the wire back on the press, once the picture has it", async () => {
      await declare("theme");
      const drawn = joined();
      drawn.steps[1] = step({ id: 12, name: "Write it up", inputs: [{ name: "theme", kind: "value", required: false }] });
      drawn.wires = [{ id: 77, fromId: 11, fromExitName: "完了", fromPortName: "theme", toId: 12, toPortName: "theme" }];
      await render({ action: drawn, stepId: 12, onRemoved: () => undefined });
      await act(async () => button(t("auto.step.joinedUndo")).click());
      expect(hoisted.clearWire).toHaveBeenCalledWith(77);
      expect(container.querySelector(".autostep__joined")).toBeNull();
    });

    it("wires nothing where no step before it hands on one of that name", async () => {
      await declare("draft");
      expect(hoisted.declareInput).toHaveBeenCalled();
      expect(hoisted.setWire).not.toHaveBeenCalled();
      expect(container.querySelector(".autostep__joined")).toBeNull();
    });

    it("wires nothing from a step on a branch beside it", async () => {
      const beside = joined();
      beside.edges = [];
      await declare("theme", beside);
      expect(hoisted.setWire).not.toHaveBeenCalled();
    });

    it("wires nothing where the input was refused", async () => {
      hoisted.declareInput.mockRejectedValue(new Error("taken"));
      await declare("theme");
      expect(hoisted.setWire).not.toHaveBeenCalled();
    });
  });

  it("writes the report switch onto the step", async () => {
    await render({ action: action(), stepId: 11, onRemoved: () => undefined });
    const box = switchOf(t("auto.step.reportToTask"));
    expect(box.checked).toBe(false);
    await act(async () => box.click());
    expect(hoisted.editStep).toHaveBeenCalledWith(11, { reportToTask: true });
  });

  it.each([
    ["auto.give.history", { history: false }],
    ["auto.give.taskNotes", { taskNotes: false }],
    ["auto.give.taskDecisions", { taskDecisions: false }],
    ["auto.give.taskComments", { taskComments: false }],
  ] as const)(
    "hands the step each part unless the reader lets its toggle up, and writes that onto the step: %s",
    async (label, patch) => {
      await render({ action: action(), stepId: 11, onRemoved: () => undefined });
      const toggle = button(t(label));
      expect(toggle.getAttribute("aria-pressed")).toBe("true");
      await act(async () => toggle.click());
      expect(hoisted.editStep).toHaveBeenCalledWith(11, patch);
    },
  );
});

describe("how the step is carried out", () => {
  const script = { program: "/bin/sh", args: ["-c", "echo hi"], timeoutMinutes: 30 };
  /** The box a script field is written in, by its label. */
  const field = (key: "auto.step.program" | "auto.step.args" | "auto.step.timeout") =>
    container.querySelector<HTMLInputElement | HTMLTextAreaElement>(`[aria-label="${t(key)}"]`);
  const leave = (box: Element) =>
    act(async () => box.dispatchEvent(new FocusEvent("focusout", { bubbles: true })));

  it("draws an AI's step with its prompt and what it is handed, and no command", async () => {
    await render({ action: action(), stepId: 11, onRemoved: () => undefined });
    expect(button(t("auto.step.byAi")).getAttribute("aria-pressed")).toBe("true");
    expect(field("auto.step.program")).toBeNull();
    expect(container.querySelector(`[aria-label="${t("auto.step.prompt")}"]`)).not.toBeNull();
    expect(button(t("auto.give.history"))).toBeDefined();
  });

  it("draws a script step with its command, arguments and timeout, and no prompt", async () => {
    await render({ action: action({ steps: [step({ script })] }), stepId: 11, onRemoved: () => undefined });
    expect(button(t("auto.step.byScript")).getAttribute("aria-pressed")).toBe("true");
    expect(field("auto.step.program")!.value).toBe("/bin/sh");
    expect(field("auto.step.args")!.value).toBe("-c\necho hi");
    expect(field("auto.step.timeout")!.value).toBe("30");
    expect(container.querySelector(`[aria-label="${t("auto.step.prompt")}"]`)).toBeNull();
    expect(buttons().some((one) => one.textContent === t("auto.give.history"))).toBe(false);
    expect(container.textContent).not.toContain(t("auto.step.interactive"));
    expect(container.textContent).toContain(t("auto.step.reportToTask"));
  });

  it("writes the script whole when the caret leaves a box, an argument to a line", async () => {
    await render({ action: action({ steps: [step({ script })] }), stepId: 11, onRemoved: () => undefined });
    const args = field("auto.step.args")!;
    await typeInto(args, "-c\n\necho bye\n");
    await leave(args);
    expect(hoisted.editStep).toHaveBeenCalledWith(11, {
      script: { program: "/bin/sh", args: ["-c", "echo bye"], timeoutMinutes: 30 },
    });
  });

  it("writes nothing on the switch to a script until the command is written", async () => {
    await render({ action: action(), stepId: 11, onRemoved: () => undefined });
    await act(async () => button(t("auto.step.byScript")).click());
    expect(hoisted.editStep).not.toHaveBeenCalled();
    expect(container.querySelector(`[aria-label="${t("auto.step.prompt")}"]`)).toBeNull();
    const timeout = field("auto.step.timeout")!;
    await leave(timeout);
    expect(hoisted.editStep).not.toHaveBeenCalled();
    const program = field("auto.step.program")!;
    await typeInto(program, "/usr/bin/python3");
    await leave(program);
    expect(hoisted.editStep).toHaveBeenCalledWith(11, {
      script: { program: "/usr/bin/python3", args: [], timeoutMinutes: undefined },
    });
  });

  it("clears the script on the switch back to an AI", async () => {
    await render({ action: action({ steps: [step({ script })] }), stepId: 11, onRemoved: () => undefined });
    await act(async () => button(t("auto.step.byAi")).click());
    expect(hoisted.editStep).toHaveBeenCalledWith(11, { script: null });
  });

  describe("a clean room", () => {
    const room = () => action({ steps: [step({ cleanRoom: true })] });
    /** The kinds a row of choices offers, by their labels. */
    const offered = (choices: Element) =>
      [...choices.querySelectorAll<HTMLOptionElement | HTMLButtonElement>("option, [role=radio]")].map(
        (one) => one.textContent,
      );
    const noTask = [t("auto.kind.value"), t("auto.kind.file")];

    it("writes the switch onto an AI's step", async () => {
      await render({ action: action(), stepId: 11, onRemoved: () => undefined });
      const box = switchOf(t("auto.step.cleanRoom"));
      expect(box.checked).toBe(false);
      await act(async () => box.click());
      expect(hoisted.editStep).toHaveBeenCalledWith(11, { cleanRoom: true });
    });

    it("stands beside the interactive switch, each on its own", async () => {
      await render({
        action: action({ steps: [step({ cleanRoom: true, interactive: true })] }),
        stepId: 11,
        onRemoved: () => undefined,
      });
      expect(switchOf(t("auto.step.cleanRoom")).checked).toBe(true);
      expect(switchOf(t("auto.step.interactive")).checked).toBe(true);
    });

    it("is not offered on a script step", async () => {
      await render({
        action: action({ steps: [step({ script: { program: "/bin/sh", args: [], timeoutMinutes: 30 } })] }),
        stepId: 11,
        onRemoved: () => undefined,
      });
      expect(container.textContent).not.toContain(t("auto.step.cleanRoom"));
      expect(container.textContent).not.toContain(t("auto.step.cleanRoomHint"));
    });

    it("says under the switch what it keeps out and what it does not, before it is pressed", async () => {
      await render({ action: action(), stepId: 11, onRemoved: () => undefined });
      const hint = [...container.querySelectorAll(".autostep__hint")].find(
        (one) => one.textContent === t("auto.step.cleanRoomHint"),
      );
      expect(hint).toBeDefined();
      expect(hint!.textContent).toContain("Claude Code");
    });

    it("never words a clean room as a safeguard, in any language", () => {
      const words = /safe|secur|sandbox|isolat|安全|隔離|サンドボックス|守/i;
      for (const [lang, one] of Object.entries(DICTIONARIES)) {
        const text = one?.ui["auto.step.cleanRoomHint"];
        expect(text, lang).toBeDefined();
        expect(text, lang).toContain("Claude Code");
        expect(text, lang).not.toMatch(words);
      }
    });

    it("lets none of what the step is handed be pressed, and draws each off", async () => {
      await render({ action: room(), stepId: 11, onRemoved: () => undefined });
      for (const label of ["auto.give.history", "auto.give.taskNotes", "auto.give.taskDecisions", "auto.give.taskComments"] as const) {
        const toggle = button(t(label));
        expect(toggle.disabled).toBe(true);
        expect(toggle.getAttribute("aria-pressed")).toBe("false");
        await act(async () => toggle.click());
      }
      expect(hoisted.editStep).not.toHaveBeenCalled();
    });

    it("offers no task kind to an input declared", async () => {
      await render({ action: room(), stepId: 11, onRemoved: () => undefined });
      await act(async () => addOf(t("auto.decl.inputs")).click());
      expect(offered(declareLine(t("auto.decl.inputName")).querySelector("select")!)).toEqual(noTask);
    });

    it("offers no task kind to an output declared on a way out", async () => {
      await render({ action: room(), stepId: 11, onRemoved: () => undefined });
      await act(async () => container.querySelector<HTMLButtonElement>(".autodecl__plus")!.click());
      expect(offered(container.querySelector(".autoout__kinds")!)).toEqual(noTask);
    });

    describe("the files it reads", () => {
      const file = { id: 31, name: "spec", path: "docs/spec.md" };
      const withFile = () => action({ steps: [step({ cleanRoom: true, files: [file] })] });
      const rowOf = () => container.querySelector<HTMLDivElement>(".autostep__file")!;
      const boxOf = (row: Element, label: string) =>
        row.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`)!;
      const leave = (box: HTMLInputElement) =>
        act(async () => box.dispatchEvent(new FocusEvent("focusout", { bubbles: true })));

      it("are listed on a clean room step alone", async () => {
        await render({
          action: action({ steps: [step({ files: [file] })] }),
          stepId: 11,
          onRemoved: () => undefined,
        });
        expect(container.textContent).not.toContain(t("auto.step.files"));
        expect(container.querySelector(".autostep__file")).toBeNull();
        await render({ action: withFile(), stepId: 11, onRemoved: () => undefined });
        expect(container.textContent).toContain(t("auto.step.files"));
        expect(boxOf(rowOf(), t("auto.step.fileName")).value).toBe("spec");
        expect(boxOf(rowOf(), t("auto.step.filePath")).value).toBe("docs/spec.md");
        expect(rowOf().querySelector(".autoswitch")).toBeNull();
      });

      it("adds one with its name and its path", async () => {
        await render({ action: room(), stepId: 11, onRemoved: () => undefined });
        expect(container.querySelector(".autostep__file")).toBeNull();
        await act(async () => addOf(t("auto.step.files")).click());
        const row = rowOf();
        const add = [...row.querySelectorAll("button")].find((one) => one.textContent === t("auto.step.add"))!;
        await typeInto(boxOf(row, t("auto.step.fileName")), " spec ");
        expect(add.disabled).toBe(true);
        await typeInto(boxOf(row, t("auto.step.filePath")), "docs/spec.md");
        expect(row.querySelector(".autoswitch")).toBeNull();
        await act(async () => add.click());
        expect(hoisted.addFile).toHaveBeenCalledWith(11, { name: "spec", path: "docs/spec.md" });
        expect(container.querySelector(".autostep__file")).toBeNull();
      });

      it("keeps what was typed where core refuses it", async () => {
        hoisted.addFile.mockRejectedValue(new Error("taken"));
        await render({ action: room(), stepId: 11, onRemoved: () => undefined });
        await act(async () => addOf(t("auto.step.files")).click());
        await typeInto(boxOf(rowOf(), t("auto.step.fileName")), "spec");
        await typeInto(boxOf(rowOf(), t("auto.step.filePath")), "../spec.md");
        await act(async () => button(t("auto.step.add")).click());
        expect(boxOf(rowOf(), t("auto.step.filePath")).value).toBe("../spec.md");
        expect(container.textContent).toContain("taken");
      });

      it("writes a name and a path when the caret leaves the box, and nothing for one unchanged", async () => {
        await render({ action: withFile(), stepId: 11, onRemoved: () => undefined });
        const name = boxOf(rowOf(), t("auto.step.fileName"));
        await leave(name);
        expect(hoisted.editFile).not.toHaveBeenCalled();
        await typeInto(name, "brief");
        expect(hoisted.editFile).not.toHaveBeenCalled();
        await leave(name);
        expect(hoisted.editFile).toHaveBeenCalledWith(31, { name: "brief" });
        const path = boxOf(rowOf(), t("auto.step.filePath"));
        await typeInto(path, "docs/brief.md");
        await leave(path);
        expect(hoisted.editFile).toHaveBeenCalledWith(31, { path: "docs/brief.md" });
      });

      it("puts back a box left empty rather than writing it", async () => {
        await render({ action: withFile(), stepId: 11, onRemoved: () => undefined });
        const path = boxOf(rowOf(), t("auto.step.filePath"));
        await typeInto(path, "  ");
        await leave(path);
        expect(hoisted.editFile).not.toHaveBeenCalled();
        expect(path.value).toBe("docs/spec.md");
      });

      it("writes where it goes inside the room, and takes it away once the box is emptied", async () => {
        await render({ action: withFile(), stepId: 11, onRemoved: () => undefined });
        const room = boxOf(rowOf(), tf("auto.step.roomPathOf", { name: "spec" }));
        expect(room.value).toBe("");
        await leave(room);
        expect(hoisted.editFile).not.toHaveBeenCalled();
        await typeInto(room, " ref/spec.md ");
        await leave(room);
        expect(hoisted.editFile).toHaveBeenCalledWith(31, { roomPath: "ref/spec.md" });
        await render({
          action: action({ steps: [step({ cleanRoom: true, files: [{ ...file, roomPath: "ref/spec.md" }] })] }),
          stepId: 11,
          onRemoved: () => undefined,
        });
        const held = boxOf(rowOf(), tf("auto.step.roomPathOf", { name: "spec" }));
        expect(held.value).toBe("ref/spec.md");
        await typeInto(held, "");
        await leave(held);
        expect(hoisted.editFile).toHaveBeenCalledWith(31, { roomPath: null });
      });

      it("takes it off the list", async () => {
        await render({ action: withFile(), stepId: 11, onRemoved: () => undefined });
        await act(async () => [...rowOf().querySelectorAll("button")].find((one) => one.textContent === t("auto.step.remove"))!.click());
        expect(hoisted.removeFile).toHaveBeenCalledWith(31);
        });
      });

    describe("a file output", () => {
      const report = { name: "report", kind: "file" as const, required: true, placeAt: "docs/review.md" };
      const withReport = (over: Partial<AutomationStepDto> = {}) =>
        action({
          steps: [
            step({
              cleanRoom: true,
              exits: [
                { id: 10, name: "完了", outputs: [report, { name: "verdict", kind: "value", required: true }] },
                { id: 19, name: "*", outputs: [{ name: "trace", kind: "file", required: false }] },
              ],
              ...over,
            }),
          ],
        });
      const box = (label: string) => container.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`);
      const leave = (one: HTMLInputElement) =>
        act(async () => one.dispatchEvent(new FocusEvent("focusout", { bubbles: true })));

      it("writes where it is copied to and its extension when the caret leaves each box", async () => {
        await render({ action: withReport(), stepId: 11, onRemoved: () => undefined });
        const placeAt = box(tf("auto.step.placeAtOf", { name: "report" }))!;
        expect(placeAt.value).toBe("docs/review.md");
        await typeInto(placeAt, " out/review.md ");
        await leave(placeAt);
        expect(hoisted.editOutput).toHaveBeenCalledWith(10, "report", { placeAt: "out/review.md" });
        const ext = box(tf("auto.step.extOf", { name: "report" }))!;
        await typeInto(ext, ".json");
        await leave(ext);
        expect(hoisted.editOutput).toHaveBeenCalledWith(10, "report", { ext: ".json" });
      });

      it("takes what a box held away once it is emptied, and writes nothing it already holds", async () => {
        await render({ action: withReport(), stepId: 11, onRemoved: () => undefined });
        const placeAt = box(tf("auto.step.placeAtOf", { name: "report" }))!;
        await leave(placeAt);
        expect(hoisted.editOutput).not.toHaveBeenCalled();
        await typeInto(placeAt, "");
        await leave(placeAt);
        expect(hoisted.editOutput).toHaveBeenCalledWith(10, "report", { placeAt: null });
      });

      it("has no boxes for an output that is not a file, nor on a step that is no clean room", async () => {
        await render({ action: withReport(), stepId: 11, onRemoved: () => undefined });
        expect(box(tf("auto.step.placeAtOf", { name: "verdict" }))).toBeNull();
        await render({ action: withReport({ cleanRoom: false }), stepId: 11, onRemoved: () => undefined });
        expect(box(tf("auto.step.placeAtOf", { name: "report" }))).toBeNull();
      });

      it("writes where it is written inside the room, and takes it away once the box is emptied", async () => {
        await render({ action: withReport(), stepId: 11, onRemoved: () => undefined });
        const room = box(tf("auto.step.roomPathOf", { name: "report" }))!;
        expect(room.value).toBe("");
        await typeInto(room, " out/report.md ");
        await leave(room);
        expect(hoisted.editOutput).toHaveBeenCalledWith(10, "report", { roomPath: "out/report.md" });
        await render({
          action: withReport({
            exits: [
              { id: 10, name: "完了", outputs: [{ ...report, roomPath: "out/report.md" }] },
              { id: 19, name: "*", outputs: [] },
            ],
          }),
          stepId: 11,
          onRemoved: () => undefined,
        });
        expect(room.value).toBe("out/report.md");
        await typeInto(room, "");
        await leave(room);
        expect(hoisted.editOutput).toHaveBeenCalledWith(10, "report", { roomPath: null });
      });

      it("has no room path on the error way out, nor on a step that is no clean room", async () => {
        await render({ action: withReport(), stepId: 11, onRemoved: () => undefined });
        expect(box(tf("auto.step.placeAtOf", { name: "trace" }))).not.toBeNull();
        expect(box(tf("auto.step.roomPathOf", { name: "trace" }))).toBeNull();
        expect(box(tf("auto.step.roomPathOf", { name: "verdict" }))).toBeNull();
        await render({ action: withReport({ cleanRoom: false }), stepId: 11, onRemoved: () => undefined });
        expect(box(tf("auto.step.roomPathOf", { name: "report" }))).toBeNull();
      });

      describe("the file it rewrites", () => {
        const sources: Partial<AutomationStepDto> = {
          inputs: [
            { name: "spec", kind: "file", required: true, roomPath: "in/spec.md" },
            { name: "score", kind: "value", required: true, roomPath: "in/score.txt" },
          ],
          files: [{ id: 7, name: "spec", path: "docs/spec.md", roomPath: "ref/spec.md" }],
        };
        const rewritesOf = (name: string) =>
          container.querySelector<HTMLSelectElement>(`select[aria-label="${tf("auto.step.rewritesOf", { name })}"]`);
        const rewriting = (rewrites: AutomationPortDto["rewrites"], over: Partial<AutomationStepDto> = {}) =>
          withReport({
            ...sources,
            exits: [
              { id: 10, name: "完了", outputs: [{ ...report, rewrites }] },
              { id: 19, name: "*", outputs: [{ name: "trace", kind: "file", required: false }] },
            ],
            ...over,
          });

        it("offers the step's file inputs and the files it reads, and no value", async () => {
          await render({ action: withReport(sources), stepId: 11, onRemoved: () => undefined });
          const options = [...rewritesOf("report")!.options].map((one) => [one.value, one.textContent]);
          expect(options).toEqual([
            ["", t("auto.step.rewritesNone")],
            ["input:spec", "spec"],
            ["file:spec", "spec"],
          ]);
        });

        it("writes the file picked, an input and a file the step reads told apart", async () => {
          await render({ action: withReport(sources), stepId: 11, onRemoved: () => undefined });
          await pick(rewritesOf("report")!, "input:spec");
          expect(hoisted.editOutput).toHaveBeenCalledWith(10, "report", { rewrites: { kind: "input", name: "spec" } });
          await pick(rewritesOf("report")!, "file:spec");
          expect(hoisted.editOutput).toHaveBeenCalledWith(10, "report", { rewrites: { kind: "file", name: "spec" } });
        });

        it("shows the path of the file it rewrites in place of its own box", async () => {
          await render({ action: rewriting({ kind: "file", name: "spec" }), stepId: 11, onRemoved: () => undefined });
          expect(rewritesOf("report")!.value).toBe("file:spec");
          expect(box(tf("auto.step.roomPathOf", { name: "report" }))).toBeNull();
          expect(container.textContent).toContain("ref/spec.md");
          await render({ action: rewriting({ kind: "input", name: "spec" }), stepId: 11, onRemoved: () => undefined });
          expect(container.textContent).toContain("in/spec.md");
        });

        it("says so where the file it rewrites has no path yet", async () => {
          await render({
            action: rewriting({ kind: "input", name: "spec" }, { inputs: [{ name: "spec", kind: "file", required: true }] }),
            stepId: 11,
            onRemoved: () => undefined,
          });
          expect(container.textContent).toContain(t("auto.step.rewritesPathNone"));
        });

        it("takes it away when nothing is picked", async () => {
          await render({ action: rewriting({ kind: "input", name: "spec" }), stepId: 11, onRemoved: () => undefined });
          await pick(rewritesOf("report")!, "");
          expect(hoisted.editOutput).toHaveBeenCalledWith(10, "report", { rewrites: null });
        });

        it("is not offered on the error way out, nor on a step that is no clean room", async () => {
          await render({ action: withReport(sources), stepId: 11, onRemoved: () => undefined });
          expect(rewritesOf("trace")).toBeNull();
          await render({ action: withReport({ ...sources, cleanRoom: false }), stepId: 11, onRemoved: () => undefined });
          expect(rewritesOf("report")).toBeNull();
        });
      });
    });

    describe("an input", () => {
      const withInputs = (over: Partial<AutomationStepDto> = {}) =>
        action({
          steps: [
            step({
              cleanRoom: true,
              inputs: [
                { name: "brief", kind: "file", required: true, roomPath: "in/brief.md" },
                { name: "score", kind: "value", required: true },
              ],
              ...over,
            }),
          ],
        });
      const box = (label: string) => container.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`);
      const leave = (one: HTMLInputElement) =>
        act(async () => one.dispatchEvent(new FocusEvent("focusout", { bubbles: true })));

      it("writes where a value or a file goes inside the room when the caret leaves the box", async () => {
        await render({ action: withInputs(), stepId: 11, onRemoved: () => undefined });
        const brief = box(tf("auto.step.roomPathOf", { name: "brief" }))!;
        expect(brief.value).toBe("in/brief.md");
        await leave(brief);
        expect(hoisted.editInput).not.toHaveBeenCalled();
        const score = box(tf("auto.step.roomPathOf", { name: "score" }))!;
        await typeInto(score, "in/score.txt");
        await leave(score);
        expect(hoisted.editInput).toHaveBeenCalledWith("step", 11, "score", { roomPath: "in/score.txt" });
        await typeInto(brief, " ");
        await leave(brief);
        expect(hoisted.editInput).toHaveBeenCalledWith("step", 11, "brief", { roomPath: null });
      });

      it("has no room path on a step that is no clean room", async () => {
        await render({ action: withInputs({ cleanRoom: false }), stepId: 11, onRemoved: () => undefined });
        expect(box(tf("auto.step.roomPathOf", { name: "brief" }))).toBeNull();
        expect(box(tf("auto.step.roomPathOf", { name: "score" }))).toBeNull();
      });
    });

    describe("MCP servers", () => {
      const server = { id: 7, name: "search", command: "/usr/bin/search", args: ["--stdio"], tools: [] };
      const withServer = () => action({ steps: [step({ cleanRoom: true, mcp: [server] })] });
      const leave = (one: HTMLElement) =>
        act(async () => one.dispatchEvent(new FocusEvent("focusout", { bubbles: true })));
      /** The first "⋯" inside one section. */
      const moreOf = (title: string) =>
        addOf(title).closest(".autosec")!.querySelector<HTMLButtonElement>(".autodecl__more")!;

      it("are not drawn on a step that is no clean room", async () => {
        await render({ action: action(), stepId: 11, onRemoved: () => undefined });
        expect(container.textContent).not.toContain(t("auto.step.mcp"));
      });

      it("are added with a name and the program, and nothing else", async () => {
        await render({ action: room(), stepId: 11, onRemoved: () => undefined });
        await act(async () => addOf(t("auto.step.mcp")).click());
        const line = declareLine(t("auto.step.mcpName"));
        const [name, command] = [...line.querySelectorAll("input")];
        expect(button(t("auto.step.add")).disabled).toBe(true);
        await typeInto(name, "search");
        await typeInto(command, "/usr/bin/search");
        await act(async () => button(t("auto.step.add")).click());
        expect(hoisted.addMcp).toHaveBeenCalledWith(11, {
          name: "search",
          command: "/usr/bin/search",
          args: [],
          tools: [],
        });
      });

      it("are changed field by field on their ⋯, the tools written whole", async () => {
        await render({ action: withServer(), stepId: 11, onRemoved: () => undefined });
        expect(container.textContent).toContain("/usr/bin/search");
        await act(async () => moreOf(t("auto.step.mcp")).click());
        const tools = container.querySelector<HTMLTextAreaElement>(`textarea[aria-label="${t("auto.step.mcpTools")}"]`)!;
        await typeInto(tools, "find\n\nread\n");
        await leave(tools);
        expect(hoisted.editMcp).toHaveBeenCalledWith(7, { tools: ["find", "read"] });
        const name = container.querySelector<HTMLInputElement>(`input[aria-label="${t("auto.step.mcpName")}"]`)!;
        await typeInto(name, "");
        await leave(name);
        expect(name.value).toBe("search");
        expect(hoisted.editMcp).toHaveBeenCalledTimes(1);
      });

      it("are taken away by the press on their ⋯", async () => {
        await render({ action: withServer(), stepId: 11, onRemoved: () => undefined });
        await act(async () => moreOf(t("auto.step.mcp")).click());
        await act(async () => button(t("auto.step.remove")).click());
        expect(hoisted.removeMcp).toHaveBeenCalledWith(7);
      });
    });

    it("still offers the task kinds on a step that is no clean room", async () => {
      await render({ action: action(), stepId: 11, onRemoved: () => undefined });
      await act(async () => addOf(t("auto.decl.inputs")).click());
      expect(offered(declareLine(t("auto.decl.inputName")).querySelector("select")!)).toContain(
        t("auto.kind.taskTake"),
      );
      await act(async () => container.querySelector<HTMLButtonElement>(".autodecl__plus")!.click());
      expect(offered(container.querySelector(".autoout__kinds")!)).toContain(t("auto.kind.taskMake"));
    });
  });

  it("shows no handoff on an AI's step", async () => {
    await render({ action: action(), stepId: 11, onRemoved: () => undefined });
    expect(container.textContent).not.toContain(t("auto.step.handoff"));
  });

  it("shows the input.json and each way out's output.json the step declares, the error one aside", async () => {
    const declared = step({
      script,
      inputs: [{ name: "run ID", kind: "value", required: true }],
      exits: [
        { id: 10, name: "完了", outputs: [] },
        { id: 12, name: "red", outputs: [{ name: "failures", kind: "file", required: true }] },
        { id: 19, name: "*", outputs: [] },
      ],
    });
    await render({ action: action({ steps: [declared] }), stepId: 11, onRemoved: () => undefined });
    const samples = [...container.querySelectorAll(".autostep__sample")];
    expect(samples.map((one) => one.querySelector(".autostep__samplehead > span")!.textContent)).toEqual([
      "input.json",
      tf("auto.step.handoffExit", { name: "完了" }),
      tf("auto.step.handoffExitRequired", { name: "red", names: "failures" }),
    ]);
    expect(JSON.parse(samples[0].querySelector("pre")!.textContent!)).toEqual({ version: 1, ins: { "run ID": "…" } });
    expect(JSON.parse(samples[2].querySelector("pre")!.textContent!)).toEqual({
      version: 1,
      exit: "red",
      outs: { failures: "…" },
      report: "…",
    });
  });

  it("copies a sample on its press", async () => {
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    await render({ action: action({ steps: [step({ script })] }), stepId: 11, onRemoved: () => undefined });
    const first = container.querySelector(".autostep__sample")!;
    await act(async () => first.querySelector("button")!.click());
    expect(writeText).toHaveBeenCalledWith(first.querySelector("pre")!.textContent);
    expect(first.querySelector("button")!.textContent).toBe(t("auto.step.sampleCopied"));
  });
});

describe("what happens after a way out", () => {
  const two = action({
    steps: [step(), step({ id: 12, name: "Review", exits: [{ id: 30, name: "完了", outputs: [] }] })],
  });

  it("offers the other steps, numbered as the picture draws them, and sends the line on this picture", async () => {
    await render({ action: two, stepId: 11, onRemoved: () => undefined });
    const next = nextPicks()[0]!;
    const offered = [...next.options].map((one) => one.textContent);
    expect(offered).toContain(t("auto.step.nextGo").replace("{name}", "2. Review"));
    expect(offered.some((one) => one?.includes("1. "))).toBe(false);
    expect([...next.querySelectorAll("optgroup")].map((one) => one.label)).toEqual([
      t("auto.step.nextGroupStep"),
      t("auto.step.nextGroupExit"),
      t("auto.step.nextGroupEnd"),
    ]);
    await pick(next, "go:12");
    expect(hoisted.addEdge).toHaveBeenCalledWith(
      "action",
      { boxId: 11, exitName: "完了" },
      { ends: "go", to: 12 },
    );
  });

  it("offers leaving the action by each way out it declares, and says which", async () => {
    const declared = action({
      exits: [{ id: 20, name: "完了", outputs: [] }, { id: 21, name: "gave up", outputs: [] }],
    });
    await render({ action: declared, stepId: 11, onRemoved: () => undefined });
    const next = nextPicks()[0]!;
    expect([...next.options].map((one) => one.textContent)).toContain(
      t("auto.step.nextExit").replace("{name}", "gave up"),
    );
    await pick(next, "exit:gave up");
    expect(hoisted.addEdge).toHaveBeenCalledWith(
      "action",
      { boxId: 11, exitName: "完了" },
      { ends: "exit", exitTo: "gave up" },
    );
    await pick(next, "exit:完了");
    expect(hoisted.addEdge).toHaveBeenLastCalledWith(
      "action",
      { boxId: 11, exitName: "完了" },
      { ends: "exit", exitTo: "完了" },
    );
  });

  it("reads a line that leaves the action back as the way out it returns to", async () => {
    const leaving = action({
      exits: [{ id: 20, name: "完了", outputs: [] }, { id: 21, name: "gave up", outputs: [] }],
      edges: [{ id: 5, fromId: 11, exitName: "完了", ends: "exit", exitTo: "gave up" }],
    });
    await render({ action: leaving, stepId: 11, onRemoved: () => undefined });
    expect(nextPicks()[0]!.value).toBe("exit:gave up");
  });

  it("takes the line away where the reader says nothing is decided yet", async () => {
    const wired = action({
      steps: two.steps,
      edges: [{ id: 5, fromId: 11, exitName: "完了", toId: 12, ends: "go" }],
    });
    await render({ action: wired, stepId: 11, onRemoved: () => undefined });
    expect(nextPicks()[0]!.value).toBe("go:12");
    await pick(nextPicks()[0]!, "");
    expect(hoisted.removeEdge).toHaveBeenCalledWith(5);
  });

  it("gives the error way out that pulldown and nothing else", async () => {
    await render({ action: action(), stepId: 11, onRemoved: () => undefined });
    const cards = [...container.querySelectorAll(".autoexit")];
    expect(cards[cards.length - 1]!.classList.contains("autoexit--error")).toBe(true);
    const row = container.querySelector(".autoexit--error")!;
    expect(row.textContent).toContain(t("auto.pic.errorExit"));
    expect(row.querySelector("input")).toBeNull();
    expect(row.querySelectorAll("button")).toHaveLength(0);
    expect(row.querySelectorAll("select")).toHaveLength(1);
  });
});

describe("what Amenbo fills on the error way out (AMB-D-1234)", () => {
  // Core hands them in the order it wrote them, which need not be the order they are read in.
  const filled = [
    { name: "時刻", kind: "value" as const, required: false, fills: "time" as const },
    { name: "種類", kind: "value" as const, required: false, fills: "kind" as const },
    { name: "理由", kind: "value" as const, required: false, fills: "reason" as const },
  ];
  const failing = step({
    exits: [
      { id: 10, name: "完了", outputs: [] },
      { id: 19, name: "*", outputs: [{ name: "log", kind: "value", required: false }, ...filled] },
    ],
  });
  const waiting = step({
    id: 12,
    name: "Wait",
    exits: [{ id: 30, name: "完了", outputs: [] }],
    inputs: [{ name: "until", kind: "value", required: false }],
  });

  it("lists the kind, why and the time under Amenbo's mark, after a person's own, with nothing to edit", async () => {
    await render({ action: action({ steps: [failing] }), stepId: 11, onRemoved: () => undefined });
    const row = container.querySelector(".autoexit--error")!;
    const group = row.querySelector(".autoexit__fills")!;
    expect(group.querySelector(".actscope--builtin")!.textContent).toBe(t("auto.step.fills"));
    expect(group.getAttribute("title")).toBe(t("auto.step.fillsNote"));
    expect([...group.querySelectorAll(".actport--fills")].map((one) => one.firstChild!.textContent)).toEqual([
      "種類",
      "理由",
      "時刻",
    ]);
    const own = [...row.querySelectorAll(".actport--value")];
    expect(own.map((one) => one.firstChild!.textContent)).toEqual(["log"]);
    expect(group.contains(own[0]!)).toBe(false);
    expect(row.querySelectorAll("button")).toHaveLength(0);
  });

  it("offers each of them to another step's input, and wires the one picked", async () => {
    await render({ action: action({ steps: [failing, waiting] }), stepId: 12, onRemoved: () => undefined });
    const into = selects().find((one) => one.getAttribute("aria-label") === "until")!;
    const offered = [...into.options].map((one) => one.textContent);
    const named = `Take the next task · ${t("auto.pic.errorExit")} · 時刻`;
    expect(offered).toContain(named);
    await pick(into, [...into.options].find((one) => one.textContent === named)!.value);
    expect(hoisted.setWire).toHaveBeenCalledWith(
      "action",
      { boxId: 11, exitName: "*", portName: "時刻" },
      { boxId: 12, portName: "until" },
    );
  });
});

describe("the step a placement opens first", () => {
  it("draws the switch on, and held, on the step that is it", async () => {
    await render({ action: action(), stepId: 11, onRemoved: () => undefined });
    const box = switchOf(t("auto.act.entrySwitch"));
    expect(box.checked).toBe(true);
    expect(box.disabled).toBe(true);
  });

  it("names this step where another one is it", async () => {
    await render({
      action: action({ entryStepId: 12, steps: [step(), step({ id: 12, name: "Review" })] }),
      stepId: 11,
      onRemoved: () => undefined,
    });
    const box = switchOf(t("auto.act.entrySwitch"));
    expect(box.checked).toBe(false);
    await act(async () => box.click());
    expect(hoisted.setEntry).toHaveBeenCalledWith(4, 11);
  });
});

describe("taking a step out", () => {
  it("asks first, and hands the screen back its selection", async () => {
    const onRemoved = vi.fn();
    await render({ action: action(), stepId: 11, onRemoved });
    await act(async () => button(t("auto.act.stepRemove")).click());
    expect(hoisted.confirm).toHaveBeenCalledWith(t("auto.act.stepRemoveConfirm"));
    expect(hoisted.removeStep).toHaveBeenCalledWith(11);
    expect(onRemoved).toHaveBeenCalled();
  });

  it("writes nothing where the reader says no", async () => {
    hoisted.confirm.mockResolvedValue(false);
    const onRemoved = vi.fn();
    await render({ action: action(), stepId: 11, onRemoved });
    await act(async () => button(t("auto.act.stepRemove")).click());
    expect(hoisted.removeStep).not.toHaveBeenCalled();
    expect(onRemoved).not.toHaveBeenCalled();
  });
});
