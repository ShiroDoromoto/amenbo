// @vitest-environment jsdom
// The automations screen and the build screen's start press (`AMB-T-5254`). Only the reads are
// stubbed; the tabs, the list, the wording of each reason and what the button does all run for real.
//
// What these guard: **the screen is five tabs, from making to running, and opens on the
// definitions**, so another tab cannot quietly become the one a reader lands on; **a row's start is
// shut while its automation could not be started**, from the same check the build screen reads; **a
// row opens the build screen** in place of the list rather than beside it; **the panel beside the
// picture is opened by what was pressed** — the library by the press on an empty picture, the
// definition's own fields by "Edit" — and by nothing else; **what is in the way is listed under the
// build screen's head, in words**, every reason the check can give taking a line a person can act on;
// and **the start press is
// shut while anything is in the way**, which is the whole of what that list is for.
import { act, createElement, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  AutomationCardDto,
  AutomationDetailDto,
  AutomationLaunchBlockDto,
  AutomationLaunchCheckDto,
  AutomationPlacementDto,
  AutomationRunCardDto,
  AutomationTriggerListDto,
  EveryAutomationCardDto,
} from "../bindings/bindings";

const hoisted = vi.hoisted(() => ({
  automations: [] as AutomationCardDto[],
  everywhere: [] as EveryAutomationCardDto[],
  detail: null as AutomationDetailDto | null,
  check: null as AutomationLaunchCheckDto | null,
  launch: vi.fn(async (..._args: unknown[]): Promise<{ run: number; launch?: number }> => ({ run: 1 })),
  stop: vi.fn(async (..._args: unknown[]) => true),
  cancel: vi.fn(async (..._args: unknown[]) => {}),
  save: vi.fn(async (..._args: unknown[]) => {}),
  discard: vi.fn(async (..._args: unknown[]) => {}),
  confirm: vi.fn(async (..._args: unknown[]) => true),
  startRole: vi.fn(async (..._args: unknown[]): Promise<number[]> => [41]),
  triggers: null as AutomationTriggerListDto | null,
}));

vi.mock("../core/automations", () => ({
  useAutomations: () => hoisted.automations,
  useEveryAutomation: () => hoisted.everywhere,
  useAutomation: () => hoisted.detail,
  useLaunchCheck: () => hoisted.check,
  useAutomationActions: () => [],
  useAutomationBuiltins: () => [],
  useAutomationAction: () => null,
  insertAutomationAction: () => Promise.resolve([]),
  startAutomationRoleAtTakeTask: hoisted.startRole,
  launchAutomation: hoisted.launch,
  saveAutomation: hoisted.save,
  discardAutomation: hoisted.discard,
  forceCancelRun: hoisted.stop,
  cancelRun: hoisted.cancel,
  pauseRun: async () => {},
  pauseBeforeNextTask: async () => {},
  resumeRun: async () => {},
  // The "running" tab reads it. What that tab draws is its own test (`./runningTab.test.tsx`); here
  // it is the tab being reachable that matters.
  useLiveRuns: () => [],
  useRunHistory: () => ({ runs: [], total: 0, pageSize: 20, byEnding: { completed: 0, failed: 0, canceled: 0 } }),
  // The step panel's own write door. Nothing here presses a step, so the panel draws its "press one"
  // line and these are never called (`./automationStepPanel.test.tsx` is where they are).
  editAutomationStep: () => Promise.resolve(),
  answerAutomationCfg: () => Promise.resolve(),
  setAutomationWire: () => Promise.resolve(),
  clearAutomationWire: () => Promise.resolve(),
  // A trigger's card, opened on the "Roles" tab. What it writes is its own test
  // (`./automationTrigger.test.tsx`); here it is where the card opens, and for which role.
  useTriggerCount: () => null,
  useTriggerAxesEmpty: () => [],
  // The "triggers" tab, and the count on its name. What the tab draws is its own test
  // (`./triggersTab.test.tsx`); here it is the count, and a row opening its trigger's card.
  useTriggerList: () => hoisted.triggers,
  setAutomationTriggerEnabled: async () => {},
  holdTriggers: async () => {},
  resumeTriggers: async () => {},
}));
vi.mock("../mock/adapter", () => ({
  dataAdapter: {
    listProjects: () => [
      { id: 1, name: "amenbo" },
      { id: 3, name: "site" },
    ],
  },
}));
vi.mock("../core/dialog", () => ({ confirmDialog: hoisted.confirm }));
vi.mock("../core/boundFolders", () => ({
  useBoundFolders: () => ({ all: [], live: [], answered: true }),
}));

import { errSentence, errText, t, tf } from "../core/i18n";
import { AutomationsScreen, type AutoPlace } from "./AutomationsScreen";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/**
 * The shell's side of the screen, as small as it goes: the places the screen went to, on a trail its
 * "back" walks — which is what the shell's history does with them (`../shell/AppShell`).
 */
let trail: AutoPlace[] = [];
function Host({
  start,
  ...rest
}: {
  start: AutoPlace;
  workspaceOpen: boolean;
  onGoToRun?: (project: number, run: number | null, launch?: number | null) => void;
}) {
  const [places, setPlaces] = useState<AutoPlace[]>([start]);
  trail = places;
  return createElement(AutomationsScreen, {
    place: places[places.length - 1]!,
    onGo: (next: AutoPlace) => setPlaces((was) => [...was, next]),
    onBack: () => setPlaces((was) => (was.length > 1 ? was.slice(0, -1) : was)),
    ...rest,
  });
}

let container: HTMLDivElement;
let root: Root;

function card(over: Partial<AutomationCardDto> = {}): AutomationCardDto {
  return { id: 7, name: "Morning round", notes: "", placements: 3, archived: false, unsaved: false, ...over };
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
    ...over,
  };
}

// Where a press that started a run goes (`AMB-T-5530`).
const wentToRun = vi.fn();

async function render(workspaceOpen = true) {
  await act(async () => {
    root.render(createElement(Host, { start: { pick: 1 }, workspaceOpen, onGoToRun: wentToRun }));
  });
}

const buttons = () => [...container.querySelectorAll("button")];
function button(label: string): HTMLButtonElement {
  const found = buttons().find((b) => b.textContent?.includes(label));
  if (!found) throw new Error(`no button labelled ${label}`);
  return found;
}
/** The press that gives the picked role its start (`AMB-D-1123`). */
const roleStart = () => tf("auto.pic.roleStart", { name: t("auto.bi.takeTask.name") });
const blocks = () => [...container.querySelectorAll(".autolaunch__blocks li")].map((li) => li.textContent);


/** Open the head's "⋯" and press one of what it holds (`AMB-D-1265`). The box hangs off the page. */
async function pressMore(label: string) {
  await act(async () => {
    container.querySelector<HTMLButtonElement>(".actbuild__more")!.click();
  });
  const item = [...document.body.querySelectorAll<HTMLButtonElement>("[role=menuitem]")].find(
    (one) => one.textContent === label,
  );
  if (!item) throw new Error(`no item labelled ${label}`);
  await act(async () => { item.click(); });
}

/** Press start, and let the launch it sends land. */
async function pressStart() {
  await act(async () => {
    button(t("auto.start")).click();
    await new Promise((r) => setTimeout(r, 0));
  });
}

beforeEach(() => {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  hoisted.automations = [];
  hoisted.everywhere = [];
  hoisted.detail = null;
  hoisted.check = null;
  hoisted.triggers = null;
  hoisted.launch.mockClear();
  hoisted.launch.mockResolvedValue({ run: 1 });
  wentToRun.mockClear();
  hoisted.save.mockClear();
  hoisted.discard.mockClear();
  hoisted.confirm.mockClear();
  hoisted.confirm.mockResolvedValue(true);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("the automations screen", () => {
  it("draws the five tabs from making to running, and opens on the definitions", async () => {
    await render();
    const tabs = [...container.querySelectorAll<HTMLButtonElement>(".autotabs__tab")];
    expect(tabs.map((one) => one.textContent)).toEqual([
      t("auto.tab.automations"),
      t("auto.tab.actions"),
      t("auto.tab.triggers"),
      t("auto.tab.running"),
      t("auto.tab.history"),
    ]);
    expect(tabs[0].getAttribute("aria-selected")).toBe("true");
  });

  it("moves to the running tab", async () => {
    await render();
    const tabs = [...container.querySelectorAll<HTMLButtonElement>(".autotabs__tab")];
    await act(async () => { tabs[3].click(); });
    expect(container.querySelector(".auto__list")).toBeNull();
    expect(container.querySelector(".autoruns__none")?.getAttribute("aria-label")).toBe(t("auto.running.empty"));
  });

  it("moves to the history tab, which is read a page at a time", async () => {
    await render();
    const tabs = [...container.querySelectorAll<HTMLButtonElement>(".autotabs__tab")];
    await act(async () => { tabs[4].click(); });
    expect(container.querySelector(".autohist__filter")).not.toBeNull();
  });

  // With none, the press that makes the first one is the whole tab (`AMB-T-5523`).
  it("offers a project with no automations the press that makes the first one, and nothing else", async () => {
    await render();
    expect(container.querySelector(".autolist__first")?.textContent).toContain(t("auto.newFirst"));
    expect(container.querySelector(".autolist")).toBeNull();
    expect(container.querySelector(".auto__empty")).toBeNull();
  });

  it("names each automation and how many actions are placed on it, and starts it from its row", async () => {
    hoisted.automations = [card({ placements: 3 })];
    hoisted.check = { ready: true, blocks: [] };
    await render();
    const rows = [...container.querySelectorAll(".autolist__row")].map((one) => one.textContent ?? "");
    expect(rows[0]).toContain("Morning round");
    expect(rows[0]).toContain(tf("auto.stepCount", { count: 3 }));
    await pressStart();
    expect(hoisted.launch).toHaveBeenCalledWith(7, 1, [], true);
  });

  it("marks a row whose draft holds changes not saved, beside the version saved last", async () => {
    hoisted.automations = [
      card({ id: 1, name: "Saved", saved: { version: 2, savedAt: "2026-10-01T00:00:00Z" } }),
      card({ id: 2, name: "Edited", saved: { version: 3, savedAt: "2026-10-01T00:00:00Z" }, unsaved: true }),
      card({ id: 3, name: "Empty" }),
    ];
    await render();
    const marks = [...container.querySelectorAll(".autolist__row")].map(
      (one) => one.querySelector(".savedmark")?.textContent ?? null,
    );
    expect(marks).toEqual([
      tf("auto.saved.listVersion", { version: 2 }),
      tf("auto.saved.listVersion", { version: 3 }) + t("auto.saved.listUnsaved"),
      null,
    ]);
  });

  // Whether it could start is the press's state, and why not is read off it (`AMB-T-5523`).
  it("holds the row's start shut while something is in the way, and says what on hover", async () => {
    hoisted.automations = [card()];
    hoisted.check = { ready: false, blocks: [{ code: "automation_no_entry", message_en: "no entry", fields: {} }] };
    await render();
    expect(button(t("auto.start")).disabled).toBe(true);
    expect(container.querySelector(".autolist__start")?.getAttribute("title")).toBe(
      errSentence({ code: "automation_no_entry", message_en: "no entry", fields: {} }),
    );
  });

  it("folds the archived ones at the end of the list, under their count", async () => {
    hoisted.automations = [card({ id: 8, name: "Nightly", archived: true }), card()];
    await render();
    const names = () => [...container.querySelectorAll(".autolist__row")].map((one) => one.textContent ?? "");
    expect(names()).toHaveLength(1);
    expect(names()[0]).toContain("Morning round");
    const fold = container.querySelector<HTMLButtonElement>(".autolist__fold");
    expect(fold?.textContent).toContain(tf("auto.archivedFold", { count: 1 }));
    await act(async () => { fold?.click(); });
    expect(names()).toHaveLength(2);
    expect(names()[1]).toContain("Nightly");
  });

  it("puts the first line of an automation's notes under its name, and nothing where there are none", async () => {
    hoisted.automations = [card({ notes: "\n  Take one from the inbox and write it.  \nThen show it." }), card({ id: 8 })];
    await render();
    const rows = [...container.querySelectorAll(".autolist__row")];
    expect(rows[0].querySelector(".auto__note")?.textContent).toBe("Take one from the inbox and write it.");
    expect(rows[1].querySelector(".auto__note")).toBeNull();
  });

  it("leads each row with the automation's ID, the number the terminal names it by", async () => {
    hoisted.automations = [card({ id: 12 })];
    await render();
    const id = container.querySelector(".autolist__row .autoid")?.textContent;
    expect(id).toBe(tf("auto.id", { id: 12 }));
  });

  it("holds a row's start shut until the check answers", async () => {
    hoisted.automations = [card()];
    await render();
    expect(button(t("auto.start")).disabled).toBe(true);
  });

  it("opens the build screen in place of the list, with no panel open", async () => {
    hoisted.automations = [card()];
    hoisted.detail = detail();
    hoisted.check = { ready: true, blocks: [] };
    await render();
    await act(async () => { button("Morning round").click(); });
    expect(container.querySelector(".autolist")).toBeNull();
    expect(container.querySelector(".actbuild__head")?.textContent).toContain(t("auto.start"));
    expect(container.textContent).toContain(t("auto.build.picture"));
    expect(container.querySelector(".actpanel")).toBeNull();
  });

  // The "Roles" tab goes as the mock has it (`AMB-D-1265`): the picked role's head, its three cards,
  // the triggers aimed at it, then how it works.
  it("puts the picked role's head, its cards, its triggers and then the picture of how it works", async () => {
    hoisted.automations = [card()];
    hoisted.detail = detail({ roles: [{ id: 1, name: "Alice", headcount: 1, startsBy: "task", passes: [] }] });
    hoisted.check = { ready: true, blocks: [] };
    await render();
    await act(async () => { button("Morning round").click(); });
    const main = container.querySelector(".actbuild__main")!;
    const parts = [...main.children].map((one) =>
      one.classList.contains("autorole")
        ? "head"
        : one.classList.contains("autocards")
          ? "cards"
          : one.classList.contains("autocard--picture")
            ? "picture"
            : one.classList.contains("autocard--wrap")
              ? "triggers"
              : one.className,
    );
    expect(parts).toEqual(["head", "cards", "triggers", "picture"]);
    const cards = [...main.querySelectorAll(".autocards > .autocard > .autocard__label")].map((one) => one.textContent);
    expect(cards).toEqual([t("auto.build.roleStartsBy"), t("auto.side.headcount"), t("auto.build.roleWho")]);
    expect(main.querySelector(".autocard--picture .autocard__label")?.textContent).toBe(t("auto.build.picture"));
  });

  describe("the build screen's two tabs (AMB-D-1265)", () => {
    const alice: AutomationDetailDto["roles"][number] = { id: 1, name: "Alice", headcount: 2, startsBy: "task", passes: [] };
    const bob: AutomationDetailDto["roles"][number] = { id: 2, name: "Bob", headcount: 1, startsBy: "trigger", passes: [] };
    const aimed = {
      id: 31,
      enabled: true,
      name: "Top up",
      roleId: 2,
      when: { kind: "every" as const, minutes: 30 },
      task: { kind: "fixed" as const, title: "Look", notes: "" },
      values: [],
      nextAt: "2026-11-07T00:00:00Z",
    };
    const loose = { ...aimed, id: 32, name: "Nobody's", roleId: undefined };
    async function open() {
      hoisted.automations = [card()];
      hoisted.detail = detail({ roles: [alice, bob], triggers: [aimed, loose] });
      hoisted.check = { ready: true, blocks: [] };
      await render();
      await act(async () => { button("Morning round").click(); });
    }
    const tabs = () => [...container.querySelectorAll<HTMLButtonElement>(".actbuild__tab")];

    it("opens on the roles tab, with nothing across the roles on it", async () => {
      await open();
      expect(tabs().map((one) => [one.textContent, one.getAttribute("aria-selected")])).toEqual([
        [t("auto.build.roles"), "true"],
        [t("auto.build.all"), "false"],
      ]);
      expect(container.querySelector(".autoroles")).not.toBeNull();
      expect(container.querySelector(".autotable")).toBeNull();
      expect(container.querySelector(".autoside")).toBeNull();
      expect([...container.querySelectorAll(".autoroles__count")].map((one) => one.textContent)).toEqual([
        tf("auto.side.headcountValue", { n: 2 }),
        tf("auto.side.headcountValue", { n: 1 }),
      ]);
    });

    it("shows the table of roles, the limit and who failures go to on the whole tab, and nothing of one role", async () => {
      await open();
      await act(async () => { tabs()[1].click(); });
      expect(tabs()[1].getAttribute("aria-selected")).toBe("true");
      expect(container.querySelector(".autoroles")).toBeNull();
      expect(container.querySelector(".actbuild__canvas")).toBeNull();
      const rows = [...container.querySelectorAll<HTMLButtonElement>("button.autotable__row")];
      expect(rows.map((one) => [...one.children].map((cell) => cell.textContent))).toEqual([
        ["Alice", t("auto.build.roleStartsTask"), tf("auto.side.headcountValue", { n: 2 }), "—"],
        ["Bob", t("auto.build.roleStartsTrigger"), tf("auto.side.headcountValue", { n: 1 }), tf("auto.build.roleTriggerCount", { n: 1 })],
      ]);
      const side = [...container.querySelectorAll(".autoside > .autocard > .autocard__label")].map((one) => one.textContent);
      expect(side).toEqual([t("auto.side.runLimit"), `${t("auto.side.failuresTo")}${t("auto.side.required")}`]);
    });

    it("picks the role of a row pressed on the whole tab, on the roles tab", async () => {
      await open();
      await act(async () => { tabs()[1].click(); });
      const rows = [...container.querySelectorAll<HTMLButtonElement>("button.autotable__row")];
      await act(async () => { rows[1].click(); });
      expect(tabs()[0].getAttribute("aria-selected")).toBe("true");
      expect(container.querySelector(".autoroles__row[aria-current]")?.textContent).toContain("Bob");
      expect(container.querySelector<HTMLInputElement>(".autorole__name")?.value).toBe("Bob");
    });

    it("lists the triggers aimed at the picked role, and opens a new one aimed at it", async () => {
      await open();
      await act(async () => { button("Bob").click(); });
      const card = container.querySelector(".autocard--wrap")!;
      expect([...card.querySelectorAll(".autorole__trigger")]).toHaveLength(1);
      await act(async () => { button(t("auto.side.triggerAdd")).click(); });
      expect(container.querySelector(".autocard--picture")).toBeNull();
      expect(container.querySelector(".trigstage")).not.toBeNull();
      const picked = container.querySelector<HTMLSelectElement>(`.trigstage select[aria-label="${t("auto.trigger.role")}"]`);
      expect(picked?.value).toBe("2");
    });

    it("opens a trigger aimed at no role from the whole tab, on the roles tab", async () => {
      await open();
      await act(async () => { tabs()[1].click(); });
      await act(async () => { container.querySelector<HTMLButtonElement>(".autoall .autorole__trigger")!.click(); });
      expect(tabs()[0].getAttribute("aria-selected")).toBe("true");
      expect(container.querySelector(".trigstage")).not.toBeNull();
    });
  });

  // The tabs stay over the build screen (`AMB-T-5419`), with the automation's own tab lit.
  it("keeps the tabs over the build screen, and moves to another tab in one press", async () => {
    hoisted.automations = [card()];
    hoisted.detail = detail();
    hoisted.check = { ready: true, blocks: [] };
    await render();
    await act(async () => { button("Morning round").click(); });
    const tabs = [...container.querySelectorAll<HTMLButtonElement>(".autotabs__tab")];
    expect(tabs[0].getAttribute("aria-selected")).toBe("true");
    await act(async () => { tabs[3].click(); });
    expect(container.textContent).not.toContain(t("auto.build.picture"));
    expect(container.querySelector(".autoruns__none")?.getAttribute("aria-label")).toBe(t("auto.running.empty"));
  });

  it("goes back to the list from the lit tab, as back does", async () => {
    hoisted.automations = [card()];
    hoisted.detail = detail();
    hoisted.check = { ready: true, blocks: [] };
    await render();
    await act(async () => { button("Morning round").click(); });
    const lit = container.querySelector<HTMLButtonElement>(".autotabs__tab[aria-selected='true']");
    await act(async () => { lit?.click(); });
    expect(container.querySelector(".autolist")).not.toBeNull();
    expect(container.textContent).not.toContain(t("auto.build.picture"));
  });
});

// Every project picked in the pulldown (`AMB-D-992`): every project's definitions, each with its
// project; started from the row; a press on the row opens it here, in its own project; and a new one
// asks which project it is for.
describe("the automations screen with every project picked", () => {
  function everywhere(over: Partial<EveryAutomationCardDto> = {}): EveryAutomationCardDto {
    return { projectId: 3, projectName: "site", card: card(), ...over };
  }
  async function renderEverywhere() {
    await act(async () => {
      root.render(createElement(Host, { start: {}, workspaceOpen: true, onGoToRun: wentToRun }));
    });
  }

  it("lists every project's automations, each naming its project", async () => {
    hoisted.everywhere = [
      everywhere({ projectId: 1, projectName: "amenbo", card: card({ id: 7, name: "Morning round" }) }),
      everywhere({ projectId: 3, projectName: "site", card: card({ id: 9, name: "Publish" }) }),
    ];
    await renderEverywhere();
    const rows = [...container.querySelectorAll(".autolist__row")].map((one) => one.textContent ?? "");
    expect(rows).toHaveLength(2);
    expect(rows[0]).toContain("Morning round");
    expect(rows[0]).toContain("amenbo");
    expect(rows[1]).toContain("site");
  });

  it("offers the first one alone while no project has any", async () => {
    await renderEverywhere();
    expect(container.querySelector(".autolist__first")).not.toBeNull();
  });

  it("asks which project a new one is for, and makes nothing until one is picked", async () => {
    hoisted.everywhere = [everywhere()];
    await renderEverywhere();
    await act(async () => { button(t("auto.new")).click(); });
    const which = container.querySelector<HTMLSelectElement>(`select[aria-label="${t("auto.new.which")}"]`);
    expect(which).not.toBeNull();
    const input = container.querySelector<HTMLInputElement>(".autolist__newname input")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "Nightly");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(button(t("auto.new.make")).disabled).toBe(true);
  });

  it("opens the row's automation here, rather than going to its project", async () => {
    hoisted.everywhere = [everywhere()];
    hoisted.detail = detail({ projectId: 3 });
    hoisted.check = { ready: true, blocks: [] };
    await renderEverywhere();
    await act(async () => { button("Morning round").click(); });
    expect(container.querySelector(".autolist")).toBeNull();
    expect(container.textContent).toContain(t("auto.build.picture"));
  });

  it("starts the row's automation in the row's project", async () => {
    hoisted.everywhere = [everywhere()];
    hoisted.check = { ready: true, blocks: [] };
    await renderEverywhere();
    await pressStart();
    expect(hoisted.launch).toHaveBeenCalledWith(7, 3, [], true);
  });

  it("goes to the pane of the run it started, in the row's project", async () => {
    hoisted.everywhere = [everywhere()];
    hoisted.check = { ready: true, blocks: [] };
    hoisted.launch.mockResolvedValue({ run: 31, launch: 5 });
    await renderEverywhere();
    await pressStart();
    expect(wentToRun).toHaveBeenCalledWith(3, 31, 5);
  });

  it("holds the start shut while the check has not said it could start", async () => {
    hoisted.everywhere = [everywhere()];
    hoisted.check = { ready: false, blocks: [] };
    await renderEverywhere();
    expect(button(t("auto.start")).disabled).toBe(true);
  });

  it("puts no heading over the run tabs", async () => {
    await renderEverywhere();
    const tabs = [...container.querySelectorAll<HTMLButtonElement>(".autotabs__tab")];
    await act(async () => { tabs[3].click(); });
    expect(container.querySelector(".autotabs__head")).toBeNull();
    await act(async () => { tabs[4].click(); });
    expect(container.querySelector(".autotabs__head")).toBeNull();
  });
});

// Every move inside the screen is a place of its own, pushed onto the shell's history (`AMB-D-993`),
// and the screen's "back" walks that history rather than a state of its own.
describe("moving inside the screen", () => {
  it("pushes the row opened, the tab chosen and the project picked, each as a place", async () => {
    hoisted.automations = [card()];
    hoisted.detail = detail();
    hoisted.check = { ready: true, blocks: [] };
    await render();
    await act(async () => { button("Morning round").click(); });
    expect(trail[trail.length - 1]).toEqual({ pick: 1, tab: "automations", automation: 7, automationIn: 1 });
    await act(async () => {
      container.querySelectorAll<HTMLButtonElement>(".autotabs__tab")[1]!.click();
    });
    expect(trail[trail.length - 1]).toEqual({ pick: 1, tab: "actions" });
    const pick = container.querySelector<HTMLSelectElement>(".autopick select")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")!.set!.call(pick, "3");
      pick.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(trail[trail.length - 1]).toEqual({ pick: 3, tab: "actions" });
    expect(trail).toHaveLength(4);
  });

  it("goes back along the same trail from the build screen's own back", async () => {
    hoisted.automations = [card()];
    hoisted.detail = detail();
    hoisted.check = { ready: true, blocks: [] };
    await render();
    await act(async () => { button("Morning round").click(); });
    expect(container.querySelector(".autolist")).toBeNull();
    await act(async () => { button(t("auto.build.back")).click(); });
    expect(trail).toHaveLength(1);
    expect(container.querySelector(".autolist")).not.toBeNull();
  });
});

// The "triggers" tab (`AMB-D-1275`): how many are on stands beside its name, and a row opens its
// automation's build screen with the trigger's card open, as a place of its own (`AMB-D-993`).
describe("the triggers tab", () => {
  const trigger = {
    id: 5,
    enabled: true,
    name: "Inbox",
    when: { kind: "every" as const, minutes: 30 },
    task: { kind: "fixed" as const, title: "Look", notes: "" },
    values: [],
    nextAt: "2026-12-09T04:32:00Z",
  };
  const list = (on: number): AutomationTriggerListDto => ({
    rows: [
      {
        projectId: 1,
        projectName: "amenbo",
        automationId: 7,
        automationName: "Morning round",
        trigger,
        startsOnTime: true,
        pending: 0,
        atRunLimit: false,
        metWhileHeld: false,
      },
    ],
    projects: [{ projectId: 1, projectName: "amenbo", tally: { on, paused: 0, off: 0, pending: 0, metWhileHeld: 0 } }],
    tally: { on, paused: 0, off: 0, pending: 0, metWhileHeld: 0 },
  });

  it("counts the triggers on beside the tab's name, and says nothing where none is", async () => {
    hoisted.triggers = list(4);
    await render();
    const tab = () => container.querySelectorAll<HTMLButtonElement>(".autotabs__tab")[2]!;
    expect(tab().querySelector(".autotabs__count")?.textContent).toBe("4");
    hoisted.triggers = list(0);
    await render();
    expect(tab().querySelector(".autotabs__count")).toBeNull();
  });

  it("opens a row's automation with the trigger's card open, as a place of its own", async () => {
    hoisted.triggers = list(1);
    hoisted.detail = detail({ triggers: [trigger] });
    hoisted.check = { ready: true, blocks: [] };
    await act(async () => {
      root.render(createElement(Host, { start: { pick: 1, tab: "triggers" }, workspaceOpen: true }));
    });
    await act(async () => { container.querySelector<HTMLTableRowElement>(".trigtab__row")!.click(); });
    expect(trail[trail.length - 1]).toEqual({ pick: 1, tab: "triggers", automation: 7, automationIn: 1, trigger: 5 });
    expect(container.querySelector(".trigstage")).not.toBeNull();
  });
});

describe("arriving with an automation named", () => {
  it("opens on its build screen", async () => {
    hoisted.automations = [card()];
    hoisted.detail = detail();
    hoisted.check = { ready: true, blocks: [] };
    await act(async () => {
      root.render(createElement(Host, { start: { pick: 1, automation: 7, automationIn: 1 }, workspaceOpen: true }));
    });
    expect(container.querySelector(".autolist")).toBeNull();
    expect(container.textContent).toContain(t("auto.build.picture"));
  });
});

describe("arriving from a run's pane (AMB-T-5539)", () => {
  it("opens on the build screen with the box the run stopped at pressed", async () => {
    const read: AutomationPlacementDto = {
      id: 4,
      name: "Read",
      actionId: 904,
      global: false,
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
      steps: [],
    };
    hoisted.automations = [card()];
    hoisted.detail = detail({ placements: [read] });
    hoisted.check = { ready: true, blocks: [] };
    await act(async () => {
      root.render(createElement(Host, { start: { pick: 1, automation: 7, automationIn: 1, placement: 4 }, workspaceOpen: true }));
    });
    expect(container.querySelector(".actpanel__title")?.textContent).toBe("Read");
  });

  it("opens on the history tab", async () => {
    await act(async () => {
      root.render(createElement(Host, { start: { pick: 1, tab: "history" }, workspaceOpen: true }));
    });
    const lit = container.querySelector<HTMLButtonElement>(".autotabs__tab[aria-selected='true']");
    expect(lit?.textContent).toBe(t("auto.tab.history"));
  });

  it("opens on the running tab, where a failure nobody has acknowledged is listed (AMB-T-5672)", async () => {
    await act(async () => {
      root.render(createElement(Host, { start: { pick: 1, tab: "running" }, workspaceOpen: true }));
    });
    const lit = container.querySelector<HTMLButtonElement>(".autotabs__tab[aria-selected='true']");
    expect(lit?.textContent).toBe(t("auto.tab.running"));
  });
});

describe("the panel beside the picture", () => {
  async function open() {
    hoisted.automations = [card()];
    hoisted.detail = detail();
    hoisted.check = { ready: false, blocks: [] };
    await render();
    await act(async () => { button("Morning round").click(); });
  }
  const panelPlace = () => container.querySelector(".actpanel__head .actbuild__sec")?.textContent;

  it("opens the definition's own fields from Edit, and keeps them open on a second press", async () => {
    await open();
    await pressMore(t("auto.build.edit"));
    expect(panelPlace()).toBe(t("auto.build.edit"));
    expect(container.textContent).toContain(t("auto.about.remove"));
    await pressMore(t("auto.build.edit"));
    expect(panelPlace()).toBe(t("auto.build.edit"));
  });

  it("puts the ID on the head, and in Edit with the line the terminal takes it in", async () => {
    await open();
    expect(container.querySelector(".actbuild__head .autoid")?.textContent).toBe(tf("auto.id", { id: 7 }));
    await pressMore(t("auto.build.edit"));
    expect(container.querySelector(".actpanel")?.textContent).toContain("amenbo automation start 7");
  });

  // The panel's head is the name, the archive is a switch, and the command is copied rather than
  // explained (`AMB-T-5523`).
  it("heads Edit with the name to write, and offers the archive as a switch", async () => {
    await open();
    await pressMore(t("auto.build.edit"));
    const name = container.querySelector<HTMLInputElement>(".actpanel__head .actpanel__titleinput");
    expect(name?.value).toBe("Morning round");
    expect(container.querySelector(".actpanel__body textarea")?.getAttribute("placeholder")).toBe(t("auto.about.notesHint"));
    expect(container.querySelector(".actpanel__body input[role='switch']")).not.toBeNull();
    expect(buttons().some((b) => b.textContent === t("auto.about.copy"))).toBe(true);
  });

  it("closes from its own ×", async () => {
    await open();
    await pressMore(t("auto.build.edit"));
    await act(async () => {
      container.querySelector<HTMLButtonElement>(".actpanel__close")!.click();
    });
    expect(container.querySelector(".actpanel")).toBeNull();
  });
});

// A role takes from its own waiting tasks, so the built-in that takes a task is the one start it has,
// put on with one press wherever the picked role starts nowhere (`AMB-D-1123`).
describe("the press that gives a role its start", () => {
  const alice: AutomationDetailDto["roles"][number] = { id: 1, name: "Alice", headcount: 1, startsBy: "task", passes: [], entryPlacementId: 40 };
  const bob: AutomationDetailDto["roles"][number] = { id: 2, name: "Bob", headcount: 1, startsBy: "task", passes: [] };
  async function open(roles: AutomationDetailDto["roles"]) {
    hoisted.automations = [card()];
    hoisted.detail = detail({ roles });
    hoisted.check = { ready: false, blocks: [] };
    hoisted.startRole.mockClear();
    hoisted.startRole.mockResolvedValue([41]);
    await render();
    await act(async () => { button("Morning round").click(); });
  }
  const offered = () => buttons().some((b) => b.textContent === roleStart());

  it("puts the built-in that takes a task on as the picked role's start, without opening the library", async () => {
    await open([bob]);
    await act(async () => { button(roleStart()).click(); });
    expect(hoisted.startRole).toHaveBeenCalledWith(2);
    expect(container.querySelector(".actpanel")).toBeNull();
  });

  it("is not offered for a role that starts somewhere", async () => {
    await open([alice]);
    expect(offered()).toBe(false);
  });

  // A role added is picked once it is in, and starts nowhere: the press follows the pick, not
  // whether the picture has anything on it.
  it("follows the role picked, on a picture that already has placements", async () => {
    await open([alice, bob]);
    expect(offered()).toBe(false);
    await act(async () => { button("Bob").click(); });
    expect(offered()).toBe(true);
    await act(async () => { button("Alice").click(); });
    expect(offered()).toBe(false);
  });

  it("says what core refused under the press", async () => {
    await open([bob]);
    hoisted.startRole.mockRejectedValueOnce(new Error("role 'Bob' already starts at placement '40'"));
    await act(async () => {
      button(roleStart()).click();
      await new Promise((r) => setTimeout(r, 0));
    });
    expect(container.querySelector(".actbuild__canvas [role='alert']")?.textContent).toContain("already starts");
  });
  // A role started by a trigger takes no task (`AMB-D-1127`): its start is picked off the library, which
  // leaves out the built-in that takes a task (`AMB-D-1132`).
  it("opens the library for a role started by a trigger, in place of the press that puts on the built-in", async () => {
    await open([{ ...bob, startsBy: "trigger" }]);
    expect(offered()).toBe(false);
    await act(async () => { button(t("auto.pic.roleStartPlace")).click(); });
    expect(hoisted.startRole).not.toHaveBeenCalled();
    expect(container.querySelector(".actpanel")).not.toBeNull();
    expect(container.querySelector(".wheremark__here")?.textContent).toBe(t("auto.lib.here"));
    expect(container.querySelector(".wheremark__box")).toBeNull();
  });

  it("offers neither press for a role started by a trigger that starts somewhere", async () => {
    await open([{ ...alice, startsBy: "trigger" }]);
    expect(offered()).toBe(false);
    expect(buttons().some((b) => b.textContent === t("auto.pic.roleStartPlace"))).toBe(false);
  });
});

// Whether it can be started is the start press on the head; what is in the way is listed under the
// head only while there is something (`AMB-T-5523`).
describe("the start press on the build screen's head", () => {
  async function open(check: AutomationLaunchCheckDto) {
    hoisted.automations = [card()];
    hoisted.detail = detail();
    hoisted.check = check;
    await render();
    await act(async () => { button("Morning round").click(); });
  }

  /** One reason as the check hands it over: its code, its values, and core's English under them. */
  function reason(code: string, fields: Record<string, string> = {}): AutomationLaunchBlockDto {
    return { code, message_en: `English for ${code}`, fields };
  }

  it("puts every reason into words a person can act on", async () => {
    // Every arm core's check can answer with (`amenbo_core::ops::automation_run::Unmet`), so a reason
    // added there without words on this side is caught here rather than on somebody's screen.
    const given = [
      reason("not_ready_automation_role_starts_nowhere", { role: "Reviewer" }),
      reason("not_ready_automation_role_start_takes_no_task", { role: "Builder", step: "Read" }),
      reason("not_ready_automation_take_task_off_start", { step: "Take" }),
      reason("not_ready_automation_open_exit", { step: "Read", exit: "again" }),
      reason("not_ready_automation_unwired_input", { step: "Write", port: "folder" }),
      reason("not_ready_automation_unanswered_cfg", { step: "Write", cfg: "filter" }),
      reason("not_ready_automation_agent_missing", { step: "Write", agent: "codex-cli" }),
      reason("not_ready_automation_model_missing", { step: "Write", model: "opus-9" }),
    ];
    await open({ ready: false, blocks: given });
    // The same sentences the press's refusal is written from — this list and that one are one set of
    // words, which is the whole reason the check hands over a code (`AMB-T-5287`).
    expect(blocks()).toEqual(given.map((one) => errSentence(one)));
    // Nothing is left standing as a bare code, and nothing falls through to core's English: a reason
    // nobody wrote a sentence for would ship as `not_ready_automation_role_starts_nowhere` at the reader.
    for (const one of given) {
      expect(blocks()).not.toContain(one.code);
      expect(blocks()).not.toContain(one.message_en);
    }
    // And every value the sentence is about reaches it, rather than leaving `{step}` on the screen.
    expect(blocks().some((line) => line?.includes("codex-cli"))).toBe(true);
    expect(blocks().every((line) => line && !line.includes("{"))).toBe(true);
  });

  it("opens the box a reason is about, and leaves a reason about the whole automation a line", async () => {
    const read: AutomationPlacementDto = {
      id: 4,
      name: "Read",
      actionId: 904,
      global: false,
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
      steps: [],
    };
    hoisted.automations = [card()];
    hoisted.detail = detail({ placements: [read] });
    hoisted.check = {
      ready: false,
      blocks: [
        reason("not_ready_automation_unanswered_cfg", { step: "Read", cfg: "filter", placement: "4" }),
        reason("not_ready_automation_role_starts_nowhere", { role: "Reviewer" }),
      ],
    };
    await render();
    await act(async () => { button("Morning round").click(); });

    const lines = [...container.querySelectorAll(".autolaunch__blocks li")];
    const go = lines[0].querySelector<HTMLButtonElement>(".autolaunch__go");
    expect(go).not.toBeNull();
    expect(go!.dataset.see).toBe(t("auto.launch.see"));
    expect(lines[1].querySelector(".autolaunch__go")).toBeNull();
    // What the line says is still only the reason: the pointer to the picture is drawn after it.
    expect(blocks()[0]).toBe(errSentence(hoisted.check.blocks[0]));

    expect(container.querySelector(".actpanel")).toBeNull();
    await act(async () => { go!.click(); });
    expect(container.querySelector(".actpanel")).not.toBeNull();
  });

  it("opens the action over the picture for a reason whose gap is inside it", async () => {
    const write: AutomationPlacementDto = {
      id: 4,
      name: "Write",
      actionId: 904,
      global: false,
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
      steps: [],
    };
    hoisted.automations = [card()];
    hoisted.detail = detail({ placements: [write] });
    hoisted.check = {
      ready: false,
      blocks: [
        reason("not_ready_automation_open_exit", { step: "Review", exit: "完了", placement: "4", inside_step: "12" }),
        reason("not_ready_automation_open_exit", { step: "Write", exit: "完了", placement: "4" }),
      ],
    };
    await render();
    await act(async () => { button("Morning round").click(); });

    const lines = [...container.querySelectorAll(".autolaunch__blocks li")];
    // The same way out of the box itself is mended on the picture, and says so.
    expect(lines[1].querySelector<HTMLButtonElement>(".autolaunch__go")!.dataset.see).toBe(t("auto.launch.see"));
    const fix = lines[0].querySelector<HTMLButtonElement>(".autolaunch__go")!;
    expect(fix.dataset.see).toBe(t("auto.launch.fix"));

    expect(document.body.querySelector(".actover")).toBeNull();
    await act(async () => { fix.click(); });
    expect(document.body.querySelector(".actover")).not.toBeNull();
  });

  it("holds the button shut while anything is in the way", async () => {
    await open({ ready: false, blocks: [reason("not_ready_automation_no_steps")] });
    expect(button(t("auto.start")).disabled).toBe(true);
    expect(blocks()).toHaveLength(1);
  });

  it("offers the button once nothing is in the way, and lists nothing under the head", async () => {
    await open({ ready: true, blocks: [] });
    expect(button(t("auto.start")).disabled).toBe(false);
    expect(container.querySelector(".autolaunch")).toBeNull();
  });

  it("offers a test run of a definition never saved, while the start stays shut", async () => {
    await open({ ready: false, blocks: [reason("not_ready_automation_never_saved")] });
    expect(button(t("auto.test.run")).disabled).toBe(false);
    expect(button(t("auto.start")).disabled).toBe(true);
  });

  it("holds the test run shut too when anything else is in the way of a definition never saved", async () => {
    await open({
      ready: false,
      blocks: [reason("not_ready_automation_never_saved"), reason("not_ready_automation_no_steps")],
    });
    expect(button(t("auto.test.run")).disabled).toBe(true);
    expect(button(t("auto.start")).disabled).toBe(true);
  });
});

describe("saving on the build screen's head", () => {
  async function open(over: Partial<AutomationDetailDto>, check: AutomationLaunchCheckDto = { ready: true, blocks: [] }) {
    hoisted.automations = [card()];
    hoisted.detail = detail(over);
    hoisted.check = check;
    await render();
    await act(async () => { button("Morning round").click(); });
  }
  const head = () => container.querySelector(".actsaved")?.textContent;
  const saved = { version: 3, savedAt: "2026-10-01T09:00:00Z" };
  const startsNowhere: AutomationLaunchBlockDto = {
    code: "not_ready_automation_role_starts_nowhere",
    message_en: "English for not_ready_automation_role_starts_nowhere",
    fields: { role: "Reviewer" },
  };

  it("says nothing is saved yet, and offers no discard with no version to go back to", async () => {
    await open({ unsaved: true });
    expect(head()).toBe(t("auto.saved.never"));
    expect(button(t("auto.saved.save")).disabled).toBe(false);
    expect(button(t("auto.saved.discard")).disabled).toBe(true);
  });

  it("names the version saved last, with both presses shut while nothing is unsaved", async () => {
    await open({ saved, unsaved: false });
    expect(head()).toContain("3");
    expect(head()).not.toBe(t("auto.saved.unsaved"));
    expect(button(t("auto.saved.save")).disabled).toBe(true);
    expect(button(t("auto.saved.discard")).disabled).toBe(true);
  });

  it("saves from its press", async () => {
    await open({ saved, unsaved: true, unsavedWhole: true });
    expect(head()).toContain("3");
    await act(async () => { button(t("auto.saved.save")).click(); });
    expect(hoisted.save).toHaveBeenCalledWith(7);
  });

  it("asks before discarding, and discards nothing when the answer is no", async () => {
    await open({ saved, unsaved: true });
    hoisted.confirm.mockResolvedValueOnce(false);
    await act(async () => { button(t("auto.saved.discard")).click(); });
    expect(hoisted.confirm).toHaveBeenCalledWith(tf("auto.saved.discardConfirm", { version: 3 }));
    expect(hoisted.discard).not.toHaveBeenCalled();
    await act(async () => { button(t("auto.saved.discard")).click(); });
    expect(hoisted.discard).toHaveBeenCalledWith(7);
  });

  it("lists why it cannot be saved, shuts the press, and does not say a shared reason twice", async () => {
    await open({ unsaved: true, saveBlocks: [startsNowhere] }, { ready: false, blocks: [startsNowhere] });
    expect(container.querySelector(".autolaunch__head")?.textContent).toBe(t("auto.saved.blocked"));
    expect(blocks()).toEqual([errSentence(startsNowhere)]);
    expect(button(t("auto.saved.save")).disabled).toBe(true);
  });

  it("lists no reasons to save while nothing is unsaved", async () => {
    await open({ saved, unsaved: false, saveBlocks: [startsNowhere] });
    expect(container.querySelector(".autolaunch__head")).toBeNull();
  });

  it("puts a refused save where the reasons are", async () => {
    hoisted.save.mockRejectedValueOnce(new Error("held"));
    await open({ unsaved: true });
    await act(async () => { button(t("auto.saved.save")).click(); });
    expect(container.querySelector(".autolaunch__refused")?.textContent).toBe(errText(new Error("held")));
  });
});

// The head's presses and how changes not saved are shown (`AMB-D-1265`): "Start" goes with the saved
// version (`AMB-D-1219`), so a change left unsaved has to be hard to miss, and "Start" asks about it.
describe("the head and the changes not saved", () => {
  const alice: AutomationDetailDto["roles"][number] = { id: 1, name: "Alice", headcount: 1, startsBy: "task", passes: [] };
  const bob: AutomationDetailDto["roles"][number] = { id: 2, name: "Bob", headcount: 1, startsBy: "task", passes: [] };
  const saved = { version: 3, savedAt: "2026-10-01T09:00:00Z" };
  async function open(over: Partial<AutomationDetailDto>) {
    hoisted.automations = [card()];
    hoisted.detail = detail({ roles: [alice, bob], saved, ...over });
    hoisted.check = { ready: true, blocks: [] };
    await render();
    await act(async () => { button("Morning round").click(); });
  }
  const presses = () =>
    [...container.querySelectorAll<HTMLButtonElement>(".actbuild__presses > button")].map(
      (one) => one.getAttribute("aria-label") ?? one.textContent,
    );
  const badge = () => container.querySelector(".actbuild__changes")?.textContent;
  const tabs = () => [...container.querySelectorAll<HTMLButtonElement>(".actbuild__tab")];
  const asked = () => document.body.querySelector("[role=dialog][aria-labelledby=startunsaved-title]");
  const answer = async (label: string) => {
    const one = [...asked()!.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === label)!;
    await act(async () => {
      one.click();
      await new Promise((r) => setTimeout(r, 0));
    });
  };

  it("orders its presses discard, save, test run, start, then the ⋯", async () => {
    await open({});
    expect(presses()).toEqual([
      t("auto.saved.discard"),
      t("auto.saved.save"),
      t("auto.test.run"),
      t("auto.start"),
      t("auto.build.more"),
    ]);
  });

  it("keeps export and edit behind the ⋯", async () => {
    await open({});
    expect(buttons().some((one) => one.textContent === t("auto.saved.export"))).toBe(false);
    await act(async () => {
      container.querySelector<HTMLButtonElement>(".actbuild__more")!.click();
    });
    const items = [...document.body.querySelectorAll("[role=menuitem]")].map((one) => one.textContent);
    expect(items).toEqual([t("auto.saved.export"), t("auto.build.edit")]);
  });

  it("shows nothing unsaved while nothing is: no badge, no ●, a plain save and frame", async () => {
    await open({});
    expect(badge()).toBeUndefined();
    expect(container.querySelector(".unsaveddot")).toBeNull();
    expect(container.querySelector(".actbuild__head--unsaved")).toBeNull();
    expect(button(t("auto.saved.save")).classList.contains("actbuild__save")).toBe(false);
  });

  it("counts a role holding changes one each and what is on no role one more, yellowing save and the frame", async () => {
    await open({ unsaved: true, unsavedRoles: [1, 2], unsavedWhole: true });
    expect(badge()).toBe(tf("auto.saved.changes", { n: 3 }));
    expect(container.querySelector(".actsaved")?.textContent).toContain("3");
    expect(container.querySelector(".actbuild__head--unsaved")).not.toBeNull();
    expect(button(t("auto.saved.save")).classList.contains("actbuild__save")).toBe(true);
  });

  it("marks the Roles tab and the role a change is on, and not the Whole tab with none on no role", async () => {
    await open({ unsaved: true, unsavedRoles: [2] });
    expect(badge()).toBe(tf("auto.saved.changes", { n: 1 }));
    expect(tabs().map((one) => one.textContent)).toEqual([`${t("auto.build.roles")} ●`, t("auto.build.all")]);
    expect([...container.querySelectorAll(".autoroles__name")].map((one) => one.textContent)).toEqual(["Alice", "Bob ●"]);
  });

  it("marks the Whole tab alone for a change on no role", async () => {
    await open({ unsaved: true, unsavedWhole: true });
    expect(tabs().map((one) => one.textContent)).toEqual([t("auto.build.roles"), `${t("auto.build.all")} ●`]);
    await act(async () => { tabs()[1].click(); });
    expect(container.querySelector(".autotable .unsaveddot")).toBeNull();
  });

  it("starts at once with nothing unsaved", async () => {
    await open({});
    await pressStart();
    expect(asked()).toBeNull();
    expect(hoisted.launch).toHaveBeenCalledWith(7, 1, [], true);
  });

  it("asks before starting with changes not saved, and starts nothing on cancel", async () => {
    await open({ unsaved: true, unsavedWhole: true });
    await pressStart();
    expect(asked()?.textContent).toContain(tf("auto.launch.unsavedWhy", { version: 3 }));
    expect(hoisted.launch).not.toHaveBeenCalled();
    await answer(t("dialog.cancel"));
    expect(asked()).toBeNull();
    expect(hoisted.launch).not.toHaveBeenCalled();
    expect(hoisted.save).not.toHaveBeenCalled();
  });

  it("starts the saved version without saving when asked to", async () => {
    await open({ unsaved: true, unsavedRoles: [1] });
    await pressStart();
    await answer(t("auto.launch.startUnsaved"));
    expect(hoisted.save).not.toHaveBeenCalled();
    expect(hoisted.launch).toHaveBeenCalledWith(7, 1, [], true);
  });

  it("saves, then starts, when asked to save and start", async () => {
    await open({ unsaved: true, unsavedRoles: [1] });
    await pressStart();
    await answer(t("auto.launch.saveAndStart"));
    expect(hoisted.save).toHaveBeenCalledWith(7);
    expect(hoisted.launch).toHaveBeenCalledWith(7, 1, [], true);
    expect(hoisted.save.mock.invocationCallOrder[0]).toBeLessThan(hoisted.launch.mock.invocationCallOrder[0]);
  });

  it("starts nothing when the save is refused, and says why under the head", async () => {
    hoisted.save.mockRejectedValueOnce(new Error("held"));
    await open({ unsaved: true, unsavedRoles: [1] });
    await pressStart();
    await answer(t("auto.launch.saveAndStart"));
    expect(hoisted.launch).not.toHaveBeenCalled();
    expect(container.querySelector(".autolaunch__refused")?.textContent).toBe(errText(new Error("held")));
  });
});

describe("the press that starts a run", () => {
  async function open(check: AutomationLaunchCheckDto, workspaceOpen = true) {
    hoisted.automations = [card()];
    hoisted.detail = detail();
    hoisted.check = check;
    await render(workspaceOpen);
    await act(async () => { button("Morning round").click(); });
  }

  it("tells the launch which automation, which project and whether the workspace is standing", async () => {
    // The workspace is the shell's to know, and core refuses a launch without one — so a press that
    // did not carry the answer would be refused on a guess made here (`AMB-D-753`).
    await open({ ready: true, blocks: [] });
    await pressStart();
    expect(hoisted.launch).toHaveBeenCalledWith(7, 1, [], true);
  });

  it("refuses a press while the workspace is closed, before sending the launch", async () => {
    // Refused at the press, with the way to the workspace beside the line (`AMB-T-5590`).
    await open({ ready: true, blocks: [] }, false);
    await act(async () => { button(t("auto.start")).click(); });
    expect(hoisted.launch).not.toHaveBeenCalled();
    expect(container.textContent).toContain(errText({ code: "invalid_automation_workspace_closed", message_en: "" }));
  });

  it("says nothing of its own once the launch lands", async () => {
    // What a launch looks like is the pane arriving, which is the workspace's and not this screen's
    // (`../talk/automationStep`) — the press goes there (below). Nothing here stands in for it.
    await open({ ready: true, blocks: [] });
    await pressStart();
    expect(container.querySelector(".auto__notready")).toBeNull();
  });

  it("goes to the pane of the run it started", async () => {
    hoisted.launch.mockResolvedValue({ run: 31, launch: 5 });
    await open({ ready: true, blocks: [] });
    await pressStart();
    expect(wentToRun).toHaveBeenCalledWith(1, 31, 5);
  });

  it("goes nowhere when the launch is refused", async () => {
    hoisted.launch.mockRejectedValue({ code: "invalid", message_en: "no" });
    await open({ ready: true, blocks: [] });
    await pressStart();
    expect(wentToRun).not.toHaveBeenCalled();
  });

  /** Press start, with the launch rejecting with this. */
  async function refusedWith(err: unknown) {
    hoisted.launch.mockRejectedValue(err);
    await open({ ready: true, blocks: [] });
    await pressStart();
  }

  it("puts a refusal in front of the reader in their own language, not core's English", async () => {
    // The one a person pressing start meets most: the window the run would draw its steps in is not
    // open. It names itself, so the line is written from the dictionary (`AMB-D-413`).
    const refusal = {
      code: "invalid_automation_workspace_closed",
      message_en: "the workspace is closed — a run draws its steps in its panes, so open it and launch again",
    };
    await refusedWith(refusal);
    // The pair is what makes this a test: with no template `errText` hands back the English, and the
    // second half would then be asserting that the English is both on the screen and not.
    expect(container.textContent).toContain(errText(refusal));
    expect(container.textContent).not.toContain(refusal.message_en);
  });

  it("writes the whole of a refusal over a list — the line and every reason under it", async () => {
    // A launch check that passed when the screen drew it and failed at the press: the machine changed
    // in between. Each reason names itself as well, so none of them arrives as English inside the
    // reader's sentence.
    await refusedWith({
      code: "not_ready_automation",
      message_en: "cannot launch 'Morning round': it has no steps",
      fields: { automation: "Morning round" },
      parts: [
        { code: "not_ready_automation_agent_missing", message_en: "x", fields: { step: "Write", agent: "codex-cli" } },
        { code: "not_ready_automation_unanswered_cfg", message_en: "y", fields: { step: "Write", cfg: "filter" } },
      ],
    });
    const line = container.textContent ?? "";
    expect(line).toContain("Morning round");
    expect(line).toContain("codex-cli");
    expect(line).toContain("filter");
    // Nothing is left standing as a bare code: a reason nobody wrote a sentence for would ship as
    // `not_ready_automation_agent_missing` at the reader.
    expect(line).not.toContain("not_ready_automation");
  });

  it("falls back to core's English where the refusal names no sentence of its own", async () => {
    // The family code, which covers dozens of sentences and so holds no template. The reader gets what
    // core said rather than a blank — this is the road every uncoded refusal still takes.
    await refusedWith({ code: "invalid", message_en: "something core has no code for" });
    expect(container.textContent).toContain("something core has no code for");
  });
});

describe("an automation a run is going on (AMB-D-1015)", () => {
  const goToRun = vi.fn();
  const run: AutomationRunCardDto = {
    run: 31,
    project: 1,
    projectName: "Here",
    automation: 7,
    automationName: "Morning round",
    status: "paused",
    pauseRequested: false,
    pauseBeforeNextTask: false,
    pausableBeforeNextTask: false,
    waiting: false,
    waitsForRoom: false,
    stepsDone: 2,
    passes: [],
    reportWithheld: [],
    acknowledged: false,
  };
  async function openHeld(heldBy: AutomationRunCardDto[] = [run], over: Partial<AutomationDetailDto> = {}) {
    hoisted.automations = [card()];
    hoisted.detail = detail({ heldBy, ...over });
    hoisted.check = { ready: true, blocks: [] };
    goToRun.mockClear();
    await act(async () => {
      root.render(createElement(Host, { start: { pick: 1, automation: 7, automationIn: 1 }, workspaceOpen: true, onGoToRun: goToRun }));
    });
  }

  it("names the run using it, and goes to its pane from the band", async () => {
    await openHeld();
    expect(container.querySelector(".autoheld")?.textContent).toContain(tf("auto.held.by", { run: 31 }));
    await act(async () => { button(t("auto.held.openPane")).click(); });
    expect(goToRun).toHaveBeenCalledWith(1, 31, undefined);
  });

  it("names the version the run is on, and the one it switches to back at the start", async () => {
    await openHeld([{ ...run, version: 2 }], { saved: { version: 3, savedAt: "2026-10-05T00:00:00Z" } });
    expect(container.querySelector(".autoheld__version")?.textContent).toBe(tf("auto.held.version", { version: 2 }));
    expect(container.querySelector(".autoheld__next")?.textContent).toBe(tf("auto.held.next", { version: 3 }));
  });

  it("names no switch for a run on the newest saved version", async () => {
    await openHeld([{ ...run, version: 3 }], { saved: { version: 3, savedAt: "2026-10-05T00:00:00Z" } });
    expect(container.querySelector(".autoheld__version")?.textContent).toBe(tf("auto.held.version", { version: 3 }));
    expect(container.querySelector(".autoheld__next")).toBeNull();
  });

  it("names neither a version nor a switch for a run that points at no version", async () => {
    // Only a run that ended before runs pointed at a saved version has none; nothing is said for it.
    await openHeld([run], { saved: { version: 1, savedAt: "2026-10-05T00:00:00Z" } });
    expect(container.querySelector(".autoheld__version")).toBeNull();
    expect(container.querySelector(".autoheld__next")).toBeNull();
  });

  it("names no switch while nothing is saved", async () => {
    await openHeld();
    expect(container.querySelector(".autoheld__next")).toBeNull();
  });

  /** The moves behind the band's run mark (`../shell/RunActs`), drawn on the page's body once it is opened. */
  async function bandMoves(): Promise<HTMLButtonElement[]> {
    await act(async () => { container.querySelector<HTMLButtonElement>(".autoheld .runacts__mark")!.click(); });
    return [...document.body.querySelectorAll<HTMLButtonElement>(".runacts__one")];
  }

  it("force-cancels a going run from the band", async () => {
    hoisted.stop.mockClear();
    await openHeld([{ ...run, status: "running" }]);
    const moves = await bandMoves();
    expect(moves.some((b) => b.textContent === t("auto.run.pauseAfterAction"))).toBe(true);
    const stop = moves.find((b) => b.classList.contains("runacts__one--stop"));
    expect(stop?.textContent).toBe(t("auto.run.forceCancel"));
    await act(async () => { stop?.click(); });
    expect(hoisted.stop).toHaveBeenCalledWith(31);
  });

  it("cancels a paused run from the band, without forcing it", async () => {
    // A paused run has nothing under way, so it ends on the spot (`AMB-D-1002`).
    hoisted.stop.mockClear();
    hoisted.cancel.mockClear();
    await openHeld([{ ...run, status: "paused" }]);
    const moves = await bandMoves();
    expect(moves.some((b) => b.textContent === t("auto.run.resume"))).toBe(true);
    const cancel = moves.find((b) => b.classList.contains("runacts__one--stop"));
    expect(cancel?.textContent).toBe(t("auto.run.cancel"));
    await act(async () => { cancel?.click(); });
    expect(hoisted.cancel).toHaveBeenCalledWith(31);
    expect(hoisted.stop).not.toHaveBeenCalled();
  });

  it("offers a role that starts nowhere its start, and opens its own fields to be written", async () => {
    await openHeld([run], { roles: [{ id: 1, name: "Alice", headcount: 1, startsBy: "task", passes: [] }] });
    expect(buttons().some((b) => b.textContent === roleStart())).toBe(true);
    await pressMore(t("auto.build.edit"));
    expect(container.querySelector(".actpanel__body")).not.toBeNull();
    expect(container.querySelector("fieldset:disabled")).toBeNull();
    expect(container.querySelector<HTMLInputElement>(".actpanel__titleinput")?.disabled).toBe(false);
  });

  it("still offers a start", async () => {
    await openHeld();
    expect(button(t("auto.start")).disabled).toBe(false);
  });

  it("says nothing of runs while none is going", async () => {
    await openHeld([], { roles: [{ id: 1, name: "Alice", headcount: 1, startsBy: "task", passes: [] }] });
    expect(container.querySelector(".autoheld")).toBeNull();
    expect(buttons().some((b) => b.textContent === roleStart())).toBe(true);
  });
});
