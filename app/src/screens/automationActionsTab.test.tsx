// @vitest-environment jsdom
// The "actions" tab — the library, and the way one is made in it (`AMB-T-5329`). Only the read and
// the write doors are stubbed; the rows, the reach column, the counted sentence and what each press
// sends all run for real.
//
// What these guard: **both reaches are one list**, each row saying which library holds it, so a
// reader is never left to work out why an action they can see is not in the list they are looking
// at; **an action nobody runs says so in words** rather than counting to zero; and **a row opens the
// build screen on that action** (`AMB-T-5315`), which is where its steps and their prompts are.
//
// And on making one: **the way to make an action is there while the library is empty**, which is
// where it is most needed; **it sends a name and a reach and no prompt**, because a prompt belongs
// to a step; and **the screen opens on the row that was just made**, which is how the two halves are
// one act to the reader.
//
// And with every project picked (`AMB-D-992`): **each row names the project whose shelf holds it**,
// and **a project's own action made there asks which project**.
//
// And on the built-ins (`AMB-D-964`): **they are listed after the library's rows whichever is picked,
// saying they are Amenbo's own** under a lock, narrowed by their own segment and by the box; **a press
// opens one to be read**, by its key; and **nothing on the row moves one**. **The one that splits by its
// input is made from its row** (`AMB-D-1234`): a name, the project where every project is picked, and
// the action made is opened.
//
// And on the row's "⋯" (`AMB-T-5525`): **moving and deleting are each picked, then confirmed under
// the row**, so nothing is written on the first press whichever it is — and **every row carries it,
// whatever is picked**, since whether a row can be changed is its owner's (`AMB-D-992`).
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  AutomationActionCardDto,
  AutomationBuiltinDto,
  EveryAutomationActionCardDto,
} from "../bindings/bindings";

const hoisted = vi.hoisted(() => ({
  actions: [] as AutomationActionCardDto[],
  every: [] as EveryAutomationActionCardDto[],
  builtins: [] as AutomationBuiltinDto[],
  add: vi.fn(async (_name: string, _project: number | null) => {}),
  scope: vi.fn(async (_id: number, _project: number | null) => {}),
  remove: vi.fn(async (_id: number) => {}),
  makeSplit: vi.fn(async (_name: string, _project: number) => {}),
}));

vi.mock("../core/automations", () => ({
  useAutomationActions: () => hoisted.actions,
  useEveryAutomationAction: () => hoisted.every,
  useAutomationBuiltins: () => hoisted.builtins,
  addAutomationAction: hoisted.add,
  setAutomationActionScope: hoisted.scope,
  removeAutomationAction: hoisted.remove,
  addAutomationValueSplit: hoisted.makeSplit,
}));
vi.mock("../mock/adapter", () => ({
  dataAdapter: { listProjects: () => [{ id: 1, name: "amenbo" }, { id: 2, name: "site" }] },
}));

import { t, tf, tn } from "../core/i18n";
import { AutomationActionsTab } from "./AutomationActionsTab";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

function action(over: Partial<AutomationActionCardDto> = {}): AutomationActionCardDto {
  return {
    id: 3,
    name: "Take one",
    note: "",
    steps: 1,
    global: false,
    usedBy: 2,
    unsaved: false,
    ...over,
  };
}

/** What a press on a row asked to open, in the order it was asked. */
let opened: number[] = [];
/** The built-ins a press on a row asked to open, by key. */
let openedBuiltin: string[] = [];
const openBuiltin = (key: string) => void openedBuiltin.push(key);

async function render() {
  await act(async () => {
    root.render(
      createElement(AutomationActionsTab, {
        projectId: 1,
        onOpen: (id: number) => opened.push(id),
        onOpenBuiltin: openBuiltin,
      }),
    );
  });
}

const rows = () => [...container.querySelectorAll(".auto__row")].map((one) => one.textContent ?? "");

function button(label: string): HTMLButtonElement {
  const found = [...container.querySelectorAll("button")].find((b) => b.textContent?.includes(label));
  if (!found) throw new Error(`no button labelled ${label}`);
  return found;
}

/** The button whose words are exactly these — "Make" is inside "Make and open", so `button` would not
 *  tell the two apart. */
function exact(label: string): HTMLButtonElement {
  const found = [...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === label);
  if (!found) throw new Error(`no button reading ${label}`);
  return found;
}

/** Open a row's "⋯" and pick an item from it. */
async function fromMenu(item: string, row = 0) {
  const more = container.querySelectorAll<HTMLButtonElement>(".actlib__more")[row]!;
  await act(async () => { more.click(); });
  const picked = [...document.querySelectorAll<HTMLButtonElement>(".menu__item")].find((b) => b.textContent === item)!;
  await act(async () => { picked.click(); });
}

/** The second press under a row, which is what writes. */
const confirmUnder = (label: string) =>
  [...container.querySelectorAll<HTMLButtonElement>(".actlib__moveplace button")].find((b) => b.textContent === label)!;

/** The name box of the make form — the list's search box stands beside it. */
const nameBox = () => container.querySelector<HTMLInputElement>(".actlib__make input")!;

/** Pick a reach in the make form, which starts with none picked. */
async function pickReach(value: "project" | "global") {
  // With every project picked the project's reach names no project, so either word is the one.
  const labels = value === "project"
    ? [t("auto.actions.reachProject"), t("auto.actions.reachAnyProject")]
    : [t("auto.actions.reachGlobal")];
  const one = [...container.querySelectorAll<HTMLButtonElement>(".actlib__make .actseg__one")]
    .find((b) => labels.includes(b.textContent ?? ""))!;
  await act(async () => { one.click(); });
}

/** Typing into a controlled field: React listens for `input`, not for the value being assigned. */
function type(field: HTMLInputElement | HTMLTextAreaElement, text: string) {
  const proto = field instanceof HTMLTextAreaElement ? HTMLTextAreaElement : HTMLInputElement;
  Object.getOwnPropertyDescriptor(proto.prototype, "value")!.set!.call(field, text);
  field.dispatchEvent(new Event("input", { bubbles: true }));
}

beforeEach(() => {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  hoisted.actions = [];
  hoisted.every = [];
  opened = [];
  hoisted.add.mockReset();
  hoisted.add.mockImplementation(async () => {});
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("the library", () => {
  it("is one press that makes the first action while nothing is in it", async () => {
    await render();
    expect(container.textContent?.trim()).toBe(t("auto.actions.makeFirst"));
    expect(container.querySelector(".actlib__search")).toBeNull();
  });

  it("draws both reaches as one list, each row saying which one holds it", async () => {
    hoisted.actions = [
      action({ id: 1, name: "Report", global: true }),
      action({ id: 2, name: "Take one", global: false }),
    ];
    await render();
    expect(rows()[0]).toContain(t("auto.actions.reachGlobal"));
    expect(rows()[1]).toContain(t("auto.actions.reachProject"));
  });

  it("says how many automations run each action", async () => {
    hoisted.actions = [action({ usedBy: 4 })];
    await render();
    expect(rows()[0]).toContain(tn("auto.actions.usedBy", 4));
  });

  it("carries the first line of what an action is for, and nothing where none is written", async () => {
    hoisted.actions = [
      action({ id: 1, name: "Report", note: "\nSays what the run did\nand where it stopped" }),
      action({ id: 2, name: "Take one", note: "" }),
    ];
    await render();
    const notes = [...container.querySelectorAll(".auto__row")].map(
      (one) => one.querySelector(".auto__note")?.textContent ?? null,
    );
    expect(notes).toEqual(["Says what the run did", null]);
  });

  it("marks an action whose draft holds changes not saved, beside the version saved last", async () => {
    hoisted.actions = [
      action({ id: 1, name: "Never saved", unsaved: true }),
      action({ id: 2, name: "Saved", saved: { version: 4, savedAt: "2026-10-01T00:00:00Z" } }),
    ];
    await render();
    const marks = [...container.querySelectorAll(".auto__row")].map(
      (one) => one.querySelector(".savedmark")?.textContent ?? null,
    );
    expect(marks).toEqual([t("auto.saved.listUnsaved"), tf("auto.saved.listVersion", { version: 4 })]);
  });

  it("says an action with no step is empty, in the colour of what stops a launch", async () => {
    hoisted.actions = [action({ steps: 0 })];
    await render();
    expect(container.querySelector(".actlib__empty")?.textContent).toBe(t("auto.actions.stepsEmpty"));
  });

  it("says in words that nobody runs one, rather than counting to zero", async () => {
    hoisted.actions = [action({ usedBy: 0 })];
    await render();
    expect(rows()[0]).toContain(t("auto.actions.unused"));
    expect(rows()[0]).not.toContain(tn("auto.actions.usedBy", 0));
  });

  it("leads each row with the action's ID, the number the terminal names it by", async () => {
    hoisted.actions = [action({ id: 12 })];
    await render();
    expect(container.querySelector(".actlib__row .autoid")?.textContent).toBe(tf("auto.id", { id: 12 }));
  });
});

describe("narrowing it", () => {
  it("finds an action by what its name and its note say", async () => {
    hoisted.actions = [
      action({ id: 1, name: "Report", note: "Says what the run did" }),
      action({ id: 2, name: "Take one", note: "" }),
    ];
    await render();
    await act(async () => { type(container.querySelector<HTMLInputElement>(".actlib__search")!, "run did"); });
    expect(rows()).toHaveLength(1);
    expect(rows()[0]).toContain("Report");
  });

  it("narrows to one reach, and says so when nothing is left", async () => {
    hoisted.actions = [action({ id: 1, name: "Report", global: true })];
    await render();
    await act(async () => { button(t("auto.actions.reachProject")).click(); });
    expect(rows()).toHaveLength(0);
    expect(container.textContent).toContain(t("auto.actions.noMatch"));
  });
});

describe("opening one", () => {
  it("opens the build screen on the action the row names", async () => {
    hoisted.actions = [action({ id: 3, name: "Take one" })];
    await render();
    await act(async () => { button("Take one").click(); });
    expect(opened).toEqual([3]);
  });
});

describe("making one", () => {
  /** Open the form the way a reader does: press the one control the tab draws over the list. */
  async function openForm() {
    hoisted.actions = [action({ id: 3, name: "Take one" })];
    await render();
    await act(async () => { exact(t("auto.actions.make")).click(); });
  }

  it("opens the form from the empty library's one press", async () => {
    await render();
    await act(async () => { exact(t("auto.actions.makeFirst")).click(); });
    expect(nameBox()).not.toBeNull();
  });

  it("asks for a name and a reach, and for no prompt", async () => {
    await openForm();
    expect(container.querySelector(".actlib__make input")).not.toBeNull();
    expect(container.querySelectorAll(".actlib__make .actseg__one")).toHaveLength(2);
    expect(container.querySelector("textarea")).toBeNull();
  });

  it("makes nothing until a reach is picked", async () => {
    await openForm();
    type(nameBox(), "Review");
    expect(container.querySelector(".actlib__make .actseg__one--on")).toBeNull();
    expect(exact(t("auto.actions.makeOpen")).disabled).toBe(true);
  });

  it("makes it in this project's library when that reach is picked", async () => {
    await openForm();
    type(nameBox(), "Review");
    await pickReach("project");
    await act(async () => { exact(t("auto.actions.makeOpen")).click(); });
    expect(hoisted.add).toHaveBeenCalledWith("Review", 1);
  });

  it("makes it in the device's library when that reach is picked", async () => {
    await openForm();
    type(nameBox(), "Review");
    await pickReach("global");
    await act(async () => { exact(t("auto.actions.makeOpen")).click(); });
    expect(hoisted.add).toHaveBeenCalledWith("Review", null);
  });

  it("writes nothing while the name is blank", async () => {
    await openForm();
    await pickReach("project");
    expect(exact(t("auto.actions.makeOpen")).disabled).toBe(true);
  });

  it("opens the build screen on the row that was just made", async () => {
    hoisted.add.mockImplementation(async (name: string) => {
      hoisted.actions = [...hoisted.actions, action({ id: 9, name })];
    });
    await openForm();
    type(nameBox(), "Review");
    await pickReach("project");
    await act(async () => { exact(t("auto.actions.makeOpen")).click(); });
    // The library's query re-reads on the write, which is what draws the list again.
    await render();
    expect(opened).toEqual([9]);
  });
});

// With every project picked (`AMB-D-992`): the device's library and every project's, each row naming
// the project whose shelf holds it; a project's own action made there asks which project.
describe("the library with every project picked", () => {
  async function renderEvery() {
    await act(async () => {
      root.render(
        createElement(AutomationActionsTab, {
          projectId: null,
          onOpen: (id: number) => opened.push(id),
          onOpenBuiltin: openBuiltin,
        }),
      );
    });
  }

  it("names each row's project, and none on a global one", async () => {
    hoisted.every = [
      { projectId: null, projectName: null, card: action({ id: 5, name: "Shared", global: true }) },
      { projectId: 2, projectName: "site", card: action({ id: 3, name: "Deploy" }) },
    ];
    await renderEvery();
    const names = [...container.querySelectorAll(".actlib__project")].map((one) => one.textContent);
    expect(names).toEqual(["", "site"]);
    const ids = [...container.querySelectorAll(".actlib__row .autoid")].map((one) => one.textContent);
    expect(ids).toEqual([tf("auto.id", { id: 5 }), tf("auto.id", { id: 3 })]);
    // "This project" would name none of the projects listed.
    expect(rows()[1]).toContain(t("auto.actions.reachAnyProject"));
    expect(container.textContent).not.toContain(t("auto.actions.reachProject"));
  });

  it("offers the reaches to narrow to", async () => {
    hoisted.every = [{ projectId: null, projectName: null, card: action({ global: true }) }];
    await renderEvery();
    expect(container.querySelector(".actlib__tools .actseg")).not.toBeNull();
  });

  it("asks which project a project's own is made in, and makes nothing until one is picked", async () => {
    hoisted.every = [{ projectId: null, projectName: null, card: action({ global: true }) }];
    await renderEvery();
    await act(async () => { exact(t("auto.actions.make")).click(); });
    type(nameBox(), "Review");
    await pickReach("project");
    expect(exact(t("auto.actions.makeOpen")).disabled).toBe(true);
    const into = container.querySelector<HTMLSelectElement>(".actlib__make select")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")!.set!.call(into, "2");
      into.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await act(async () => { exact(t("auto.actions.makeOpen")).click(); });
    expect(hoisted.add).toHaveBeenCalledWith("Review", 2);
  });

  it("makes a global one without asking which project", async () => {
    hoisted.every = [{ projectId: null, projectName: null, card: action({ global: true }) }];
    await renderEvery();
    await act(async () => { exact(t("auto.actions.make")).click(); });
    type(nameBox(), "Review");
    await pickReach("global");
    expect(container.querySelector(".actlib__make select")).toBeNull();
    await act(async () => { exact(t("auto.actions.makeOpen")).click(); });
    expect(hoisted.add).toHaveBeenCalledWith("Review", null);
  });
});

// Moving a reach from the row's "⋯", whatever is picked (`AMB-D-992`): a project's own goes to the
// device's library, a global one into a project — the one picked, or one asked for — and either waits
// for a second press under the row; a refusal stays there in core's words.
describe("moving an action's reach", () => {
  beforeEach(() => {
    hoisted.scope.mockReset();
    hoisted.scope.mockResolvedValue(undefined);
  });

  async function renderAt(projectId: number | null) {
    await act(async () => {
      root.render(
        createElement(AutomationActionsTab, {
          projectId,
          onOpen: (id: number) => opened.push(id),
          onOpenBuiltin: openBuiltin,
        }),
      );
    });
  }

  it("moves a project's own action to the device's library", async () => {
    hoisted.actions = [action({ id: 3, global: false }), action({ id: 5, name: "Shared", global: true })];
    await renderAt(1);
    const moves = [...container.querySelectorAll(".actlib__moveslot button")];
    expect(moves).toHaveLength(2);
    await fromMenu(t("auto.actions.toGlobal"));
    expect(hoisted.scope).not.toHaveBeenCalled();
    await act(async () => { confirmUnder(t("auto.actions.toGlobal")).click(); });
    expect(hoisted.scope).toHaveBeenCalledWith(3, null);
    expect(opened).toEqual([]);
  });

  it("moves a global action into the project picked, which is already chosen under the row", async () => {
    hoisted.actions = [action({ id: 5, name: "Shared", global: true })];
    await renderAt(1);
    await fromMenu(t("auto.actions.toProject"));
    await act(async () => { confirmUnder(t("auto.actions.move")).click(); });
    expect(hoisted.scope).toHaveBeenCalledWith(5, 1);
  });

  it("asks which project before moving a global action with every project picked", async () => {
    hoisted.every = [{ projectId: null, projectName: null, card: action({ id: 5, name: "Shared", global: true }) }];
    await renderAt(null);
    await fromMenu(t("auto.actions.toProject"));
    const move = () => confirmUnder(t("auto.actions.move"));
    expect(move().disabled).toBe(true);
    const pick = container.querySelector<HTMLSelectElement>(".actlib__moveplace select")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")!.set!.call(pick, "2");
      pick.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await act(async () => { move().click(); });
    expect(hoisted.scope).toHaveBeenCalledWith(5, 2);
  });

  it("keeps core's refusal under the row", async () => {
    hoisted.actions = [action({ id: 3, global: false })];
    hoisted.scope.mockRejectedValue("placed by Nightly (7) in site");
    await renderAt(1);
    await fromMenu(t("auto.actions.toGlobal"));
    await act(async () => { confirmUnder(t("auto.actions.toGlobal")).click(); });
    expect(container.querySelector(".actlib__moveplace")?.textContent).toContain("Nightly");
  });
});

describe("deleting an action", () => {
  beforeEach(() => {
    hoisted.remove.mockReset();
    hoisted.remove.mockResolvedValue(undefined);
  });

  it("deletes it only on the second press, under the row", async () => {
    hoisted.actions = [action({ id: 3, global: false, usedBy: 0 })];
    await render();
    await fromMenu(t("auto.actions.remove"));
    expect(hoisted.remove).not.toHaveBeenCalled();
    await act(async () => { confirmUnder(t("auto.actions.remove")).click(); });
    expect(hoisted.remove).toHaveBeenCalledWith(3);
  });

  it("writes nothing when the second press is cancelled", async () => {
    hoisted.actions = [action({ id: 3, global: false })];
    await render();
    await fromMenu(t("auto.actions.remove"));
    await act(async () => { confirmUnder(t("auto.actions.cancel")).click(); });
    expect(container.querySelector(".actlib__moveplace")).toBeNull();
    expect(hoisted.remove).not.toHaveBeenCalled();
  });

  it("keeps core's refusal under the row", async () => {
    hoisted.actions = [action({ id: 3, global: false })];
    hoisted.remove.mockRejectedValue("2 placement(s) stand on this action");
    await render();
    await fromMenu(t("auto.actions.remove"));
    await act(async () => { confirmUnder(t("auto.actions.remove")).click(); });
    expect(container.querySelector(".actlib__moveplace")?.textContent).toContain("placement");
  });

  it("offers the menu on a global row with a project picked, too", async () => {
    hoisted.actions = [action({ id: 5, global: true })];
    await render();
    expect(container.querySelector(".actlib__more")).not.toBeNull();
  });
});

describe("the built-ins", () => {
  const take: AutomationBuiltinDto = {
    key: "task_take",
    name: "Take a task",
    does: "reserves the first task the filter finds",
    steps: [],
    halts: [],
    settings: [],
    inputs: [],
    exits: [{ name: "taken", outputs: [] }],
    usedBy: 0,
    startsARoleOnly: false,
  };

  beforeEach(() => {
    hoisted.actions = [action({ id: 3, name: "Review" })];
    hoisted.builtins = [take];
    openedBuiltin = [];
  });
  afterEach(() => {
    hoisted.builtins = [];
  });

  it("are listed after the library's rows, as Amenbo's own", async () => {
    await render();
    const all = rows();
    expect(all).toHaveLength(2);
    expect(all[0]).toContain("Review");
    expect(all[1]).toContain("Take a task");
    expect(all[1]).toContain(t("auto.actions.reachBuiltin"));
    expect(all[1]).toContain(t("auto.actions.unused"));
    expect(container.querySelectorAll(".auto__row")[1]!.querySelector('[data-icon="lock"]')).not.toBeNull();
    // A built-in is no row of the store, so it has no number to lead with.
    expect(container.querySelectorAll(".auto__row")[1]!.querySelector(".autoid")).toBeNull();
  });

  it("are narrowed by their own chip, and left out by another reach's", async () => {
    await render();
    await act(async () => { button(t("auto.actions.reachBuiltin")).click(); });
    expect(rows()).toHaveLength(1);
    expect(rows()[0]).toContain("Take a task");
    await act(async () => { button(t("auto.actions.reachProject")).click(); });
    expect(rows().some((one) => one.includes("Take a task"))).toBe(false);
  });

  it("open to be read, by key, and carry nothing that moves them", async () => {
    await render();
    const row = [...container.querySelectorAll(".actlib__line")].find((one) =>
      one.textContent?.includes("Take a task"),
    )!;
    expect(row.querySelector(".actlib__moveslot button")).toBeNull();
    await act(async () => { button("Take a task").click(); });
    expect(openedBuiltin).toEqual(["task_take"]);
    expect(opened).toEqual([]);
  });

  it("are listed with every project picked, too", async () => {
    hoisted.every = [];
    await act(async () => {
      root.render(
        createElement(AutomationActionsTab, {
          projectId: null,
          onOpen: (id: number) => opened.push(id),
          onOpenBuiltin: openBuiltin,
        }),
      );
    });
    expect(container.textContent).not.toContain(t("auto.actions.makeFirst"));
    expect(rows()[0]).toContain("Take a task");
  });
});

describe("making an action of the split by its input", () => {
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
    hoisted.actions = [action({ id: 3, name: "Review" })];
    hoisted.builtins = [split];
    hoisted.makeSplit.mockClear();
  });
  afterEach(() => {
    hoisted.builtins = [];
  });

  const splitName = () =>
    container.querySelector<HTMLInputElement>(`input[aria-label="${t("auto.split.makeName")}"]`)!;

  it("asks for a name on the row, makes it in the project picked and opens it", async () => {
    await render();
    await act(async () => {
      container.querySelector<HTMLButtonElement>(`button[aria-label="${t("auto.split.make")}"]`)!.click();
    });
    expect(exact(t("auto.actions.makeOpen")).disabled).toBe(true);
    await act(async () => type(splitName(), " Verdict "));
    await act(async () => { exact(t("auto.actions.makeOpen")).click(); });
    expect(hoisted.makeSplit).toHaveBeenCalledWith("Verdict", 1);
    hoisted.actions = [...hoisted.actions, action({ id: 8, name: "Verdict" })];
    await render();
    expect(opened).toEqual([8]);
  });

  it("asks which project where every project is picked", async () => {
    await act(async () => {
      root.render(
        createElement(AutomationActionsTab, {
          projectId: null,
          onOpen: (id: number) => opened.push(id),
          onOpenBuiltin: openBuiltin,
        }),
      );
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>(`button[aria-label="${t("auto.split.make")}"]`)!.click();
    });
    await act(async () => type(splitName(), "Verdict"));
    expect(exact(t("auto.actions.makeOpen")).disabled).toBe(true);
    const which = container.querySelector<HTMLSelectElement>(`select[aria-label="${t("auto.new.which")}"]`)!;
    await act(async () => {
      which.value = "2";
      which.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await act(async () => { exact(t("auto.actions.makeOpen")).click(); });
    expect(hoisted.makeSplit).toHaveBeenCalledWith("Verdict", 2);
  });
});
