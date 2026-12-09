// @vitest-environment jsdom
// Which face a run's pane is turned to — its roles or its terminal (`./RunPicture`).
//
// **A run's pane opens on its roles**, every run and every time, and the reader's turn is kept for
// that run's pane alone: put up again on another page it is as they left it, and the next run opens on
// its roles again — save while a step that may wait for a person runs, when it is turned to its
// terminal and turned back after (`AMB-T-5776`). **The terminal face stays mounted under the roles**,
// so the program in it is not ended by looking away. An ordinary pane has no roles and no control for
// them.
//
// **A role with a task is a desk, and the rest are on the bar** — the desks in rows, as many to a row
// as the room's width holds, all of a row as tall as its tallest, in the order they came: a pane opened
// stands them in the order the roles are defined in, one taken down and put up again for the same
// launch — its project left and come back to, or turned to its terminal and back — as they stood, a
// desk that comes is put at the end and one that goes is taken out, those after it moving up, whatever
// their seats are doing. Only those that move up slide there: one that comes fades in, one that goes
// fades out where it stood, and a desk moved by another growing, or on the first draw in sight after the
// pane was out of sight, stands at once. A desk's head says the role, how many seats are at work
// out of its headcount and a square per seat; under it a row per seat at work — its task, its time, the
// run's number and its step — the tasks waiting for it, its tasks stopped and how many wait for a
// person. A free seat has no row. The bar is under the desks, in the room they scroll in. There is no
// choice between cards and a list.
//
// **A desk's "⋯" opens the role's menu**, one at a time: the headcount for this launch alone, beside the
// default and put back to it where it differs, and the role's own stop — not while the whole launch is
// paused, and no menu at all once it has ended. A cut still letting seats go is said under the desk's
// head.
//
// **A round that needs a person, out of sight in the room, is named at the room's edge**, and the
// notice scrolls the room to it when pressed — never by itself. It is read again as the room scrolls.
//
// **A seat is pressed to read its round's terminal**, in the same pane. The terminal has a bar over
// it: the way back to the roles — the only way, the row above has no control for it — the role, the
// seat, the task, the step, how long it has run, and — where a step turned the pane — why. It names no
// other seat.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Say } from "../talk/nameplate";
import type {
  AutomationAwaitsPersonDto, AutomationLaunchAttentionDto, AutomationLaunchRoleStateDto, AutomationLaunchStateDto, AutomationRunCardDto,
  AutomationTriggerListDto, AutomationTriggerRowDto, TaskRoleDto,
} from "../bindings/bindings";
import type { BuiltinRun } from "../talk/automationStep";
import { TerminalPane } from "./TerminalPane";
import { t, tf } from "../core/i18n";
import { nextAtLabel, nextAtShort } from "../core/i18n/format";
import { RefNavProvider, type RefNav } from "../core/refNav";
import {
  attnOf, columnsOf, deskOrder, desksOf, minutesOf, noticeOf, runDesks, seatOf, seatStateOf, silenceOf, unseenOf,
} from "./RunPicture";
import { showTerminalOf } from "./runFaces";
import { deskOrderOf, forgetDeskOrdersBut, keepDeskOrder } from "./deskOrders";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// Nothing here opens a terminal, so what would draw one is stubbed out of the way.
vi.mock("../talk/agent", () => ({ mountAgentFrame: () => Promise.resolve(() => {}) }));
vi.mock("../talk/terminal", async (actual) => ({
  ...(await actual<typeof import("../talk/terminal")>()),
  endTerminal: vi.fn(async () => {}),
  pasteIntoTerminal: vi.fn(async () => {}),
}));
// The row is a live thing of its own; what it draws is not what this is about.
vi.mock("../talk/plate", () => ({
  mountPlate: () => ({
    opened: () => {}, closed: () => {}, named: () => {}, took: () => {}, stated: () => {}, numbered: () => {}, timed: () => {},
    focused: () => {}, stop: () => {}, lastOutput: () => null,
  }),
}));

/** When each run's terminal last printed, as Rust's terminals are read (`../talk/runOutputs`), and
 *  whether the pane last asked for them to be read. */
let outputs: ReadonlyMap<number, number> = new Map();
let hearing = false;
vi.mock("../talk/runOutputs", () => ({
  useRunOutputs: (hear: boolean) => {
    hearing = hear;
    return outputs;
  },
}));

/** The project's roles, as the pane reads them (`../core/projectRoles`). */
let roles: TaskRoleDto[] = [];
vi.mock("../core/projectRoles", () => ({ useProjectRoles: () => roles }));

/** The launch the pane draws, as its roles and the bar over its terminal read it (`../core/automations`). */
let launched: AutomationLaunchStateDto | null = null;
/** The project's triggers, as the bar reads when each role next starts (`../core/automations`). */
let triggers: AutomationTriggerListDto | null = null;
/** The moves a role's menu makes on its launch, caught rather than sent. */
const moves = vi.hoisted(() => ({
  set: vi.fn(async (_launch: number, _role: number, _n: number) => {}),
  reset: vi.fn(async (_launch: number, _role: number) => {}),
  hold: vi.fn(async (_launch: number, _role: number) => {}),
  release: vi.fn(async (_launch: number, _role: number) => {}),
}));
vi.mock("../core/automations", async (actual) => ({
  ...(await actual<typeof import("../core/automations")>()),
  useLaunchState: (launch: number | null) => (launch === null ? null : launched),
  useTriggerList: () => triggers,
  setLaunchHeadcount: moves.set,
  resetLaunchHeadcount: moves.reset,
  holdLaunchRole: moves.hold,
  releaseLaunchRole: moves.release,
}));

/** A run under way of the automation `automation`, as a seat of a launch carries it. */
const liveRun = (run: number, more: Partial<AutomationRunCardDto> = {}): AutomationRunCardDto => ({
  run, project: 1, projectName: "P", automation: 3, automationName: "Nightly", status: "running",
  pauseRequested: false, pauseBeforeNextTask: false, pausableBeforeNextTask: false, waiting: false, waitsForRoom: false,
  stepsDone: 1, passes: [], reportWithheld: [], acknowledged: false, ...more,
} as AutomationRunCardDto);

/** A role of a launch, with the runs `runs` in its seats. */
const launchRole = (role: number, name: string, runs: AutomationRunCardDto[], headcount = runs.length): AutomationLaunchRoleStateDto => ({
  role, name, defined: headcount, headcount, underWay: runs.length, toLetGo: 0, held: false, runs, waiting: 0, firstWaiting: [],
  atRunLimit: false, priority: 1,
});

/** Three tasks waiting for a person. */
const AWAITS: AutomationAwaitsPersonDto = { tasks: 3 };

/** The launch 5, with the roles `roles` and what needs a person's hand `attention`. */
const launchOf = (roles: AutomationLaunchRoleStateDto[], attention: AutomationLaunchAttentionDto[] = []): AutomationLaunchStateDto => ({
  launch: 5, project: 1, automation: 3, automationName: "Nightly", version: 1, status: "running", maxHeadcount: 10, maxRunLimit: 100,
  prioritized: false, definedPrioritized: false, definedPriorityOrder: roles.map((role) => role.role),
  underWay: roles.reduce((sum, role) => sum + role.underWay, 0), roles, attention,
});

/** The task `task` of the role `role`, stopped until the task `incident` closes. */
const stoppedTask = (task: number, title: string, role: number, incident = 214): AutomationLaunchAttentionDto => ({
  kind: "stopped", task, taskRef: `AMB-T-${task}`, title, role, run: 80, runTask: 90, incident, incidentRef: `AMB-T-${incident}`,
});

const role = (id: number, name: string, automationId = 3, icon: string | null = null): TaskRoleDto => ({
  id, name, icon, automationId, automationName: "Nightly", automationArchived: false,
});

/** A run that failed at its second step, as a pane come back with the app is handed it. */
const FAILED: Say = {
  automation: "Nightly", run: 15, step: "check", automationId: 3, placement: 2, box: 2, builtin: false, interactive: false, by: null, stepBy: null, cleanRoom: false, command: null, startedAt: null,
  action: null, task: null,
  state: { status: "failed", word: "Failed", pauseRequested: false, pauseBeforeNextTask: false, pausableBeforeNextTask: false, why: null, exit: null, errorExit: false, acknowledged: false },
};

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  roles = [];
  launched = null;
  triggers = null;
  forgetDeskOrdersBut([]);
  outputs = new Map();
  hearing = false;
  window.innerWidth = 1600;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

/** A pane, on a run or on none — with a terminal put up where `autoStart`, or a built-in in its place. */
async function pane(
  run: Say | null,
  { autoStart = false, builtin = null, launch = null, onGoToRun, expected, nav = {} }: {
    autoStart?: boolean; builtin?: BuiltinRun | null; launch?: number | null; onGoToRun?: (run: number) => void;
    expected?: ReadonlyMap<string, number>; nav?: RefNav;
  } = {},
): Promise<void> {
  await act(async () => {
    root.render(createElement(RefNavProvider, { value: nav, children: createElement(TerminalPane, {
      frame: run === null ? "1" : launch === null ? `run-${run.run}` : `launch-${launch}`,
      launch,
      hue: 199,
      project: 1,
      names: new Map(),
      start: { cwd: "/work/here" },
      autoStart,
      focused: true,
      run,
      expected,
      builtin,
      onOpened: () => {},
      onSaid: () => {},
      onPath: () => {},
      onClosed: () => {},
      onDrop: () => {},
      onName: () => {},
      written: "",
      onWrite: () => {},
      composeOpen: false,
      onFold: () => {},
      onFocus: () => {},
      onGoToRun,
    }) }));
  });
}

const shown = () => container.querySelector(".runroles");
/** The face the pane is turned to: the roles while they are drawn, and the terminal otherwise. */
const pressed = () => (shown() === null ? "terminal" : "roles");
/** Turn the pane to the terminal, as a reader does: the first seat pressed. */
const toTerminal = () => container.querySelector<HTMLButtonElement>("button.runseat")!.click();
/** Turn the pane back to the roles, as a reader does: the way back on the bar over the terminal. */
const toRoles = () => container.querySelector<HTMLButtonElement>(".runterm__back")!.click();
const desks = () => [...container.querySelectorAll<HTMLElement>(".runroles__desk")];
const idle = () => [...container.querySelectorAll<HTMLElement>(".runroles__idleone")];
/** The seats at work, as rows pressed for their terminal. */
const seats = () => [...container.querySelectorAll<HTMLButtonElement>("button.runseat")];

describe("the face a run's pane is turned to", () => {
  it("opens on the roles, with the terminal face kept behind them", async () => {
    await pane(FAILED);
    expect(container.querySelector(".slot__faces"), "the row above offers the roles or the terminal").toBeNull();
    expect(pressed()).toBe("roles");
    expect(shown()).not.toBeNull();
    expect(shown()?.parentElement?.classList.contains("slot__body"), "the roles are not drawn over the terminal face").toBe(true);
  });

  // The body is clipped where the roles or a card stand straight in it (`styles/global.css`), so that
  // in a pane an eighth of the page the card's "!" and the roles stay inside the frame. jsdom lays
  // nothing out, so what is pinned is the shape that rule asks for.
  it("stands the roles and the failed run's card straight in the body the clip is drawn on", async () => {
    await pane(FAILED);
    const body = container.querySelector(".slot__body");
    expect(body?.querySelector(":scope > .runroles"), "the roles are not a child of the body").not.toBeNull();
    expect(body?.querySelector(":scope > .slot__builtin.slot__runbody"), "the run's card is not a child of the body").not.toBeNull();
  });

  // With the roles up, the terminal's box is moved out past the body's edge and the clip, so that
  // xterm.js finds it off screen and stops drawing (`styles/global.css`): the rule reaches it as a
  // descendant of the body, and the bar over the run's terminal must not be inside what it moves.
  it("keeps the terminal face inside the body the roles stand in, and the bar outside it", async () => {
    await pane(FAILED, { autoStart: true });
    expect(pressed()).toBe("roles");
    const body = container.querySelector(".slot__body");
    expect(body?.querySelector(":scope > .runroles"), "the roles are not a child of the body").not.toBeNull();
    const face = body?.querySelector(".workspace__face");
    expect(face, "the terminal face is not inside the body").toBeTruthy();
    const bar = body?.querySelector(":scope > .runterm");
    expect(bar, "the bar over the run's terminal is not a child of the body").not.toBeNull();
    expect(face?.contains(bar!), "the bar would be moved out with the terminal").toBe(false);
  });

  it("turns to the terminal and back, and keeps the turn for that run's pane", async () => {
    await pane(FAILED);
    await act(async () => toTerminal());
    expect(pressed()).toBe("terminal");
    expect(shown()).toBeNull();

    // The pane comes down with its page and goes up again for the same run.
    act(() => root.unmount());
    root = createRoot(container);
    await pane(FAILED);
    expect(pressed(), "a pane back up for the same run forgot the reader's turn").toBe("terminal");

    // Another run opens on its roles, whatever the last one was turned to.
    await pane({ ...FAILED, run: 16 });
    expect(pressed()).toBe("roles");

    await pane(FAILED);
    await act(async () => toRoles());
    expect(shown()).not.toBeNull();
  });

  it("is not a question on an ordinary pane", async () => {
    await pane(null);
    expect(container.querySelector(".runterm"), "an ordinary pane has a way back to roles").toBeNull();
    expect(shown()).toBeNull();
  });
});

/// A step that may wait for a person turns the pane to its terminal while it runs (`AMB-T-5776`).
describe("a step that may wait for a person", () => {
  const RUNNING: Say = {
    ...FAILED,
    run: 21,
    step: "ask",
    state: { ...FAILED.state!, status: "running", word: "Running" },
  };
  const ASKING: Say = { ...RUNNING, interactive: true };

  it("turns the pane to its terminal while it runs, and back to the roles after it", async () => {
    await pane(RUNNING);
    expect(pressed()).toBe("roles");
    await pane(ASKING);
    expect(pressed(), "a step asking a person was left behind the roles").toBe("terminal");
    await pane({ ...RUNNING, step: "after" });
    expect(pressed()).toBe("roles");
  });

  it("leaves the terminal up after it where the reader had chosen the terminal", async () => {
    await pane({ ...RUNNING, run: 22 });
    await act(async () => toTerminal());
    await pane({ ...ASKING, run: 22 });
    await pane({ ...RUNNING, run: 22, step: "after" });
    expect(pressed()).toBe("terminal");
  });

  it("keeps a press made while it runs as the reader's choice", async () => {
    await pane({ ...ASKING, run: 23 });
    await act(async () => toRoles());
    expect(pressed()).toBe("roles");
    await pane({ ...RUNNING, run: 23, step: "after" });
    expect(pressed()).toBe("roles");
  });

  it("does not turn a run that is not going", async () => {
    await pane({ ...ASKING, run: 24, state: { ...FAILED.state!, status: "paused", word: "Paused" } });
    expect(pressed()).toBe("roles");
  });
});

/// A role with a task is a desk, and the rest are on the bar.
describe("the desks of a launch", () => {
  const FRONT: Say = {
    ...FAILED,
    run: 31,
    step: "write the tests",
    task: { ref: "AMB-T-7", title: "Fix the search filter", seq: 1 },
    round: { role: 12, startedAt: Date.now() - 65_000 },
    state: { ...FAILED.state!, status: "running", word: "Running" },
  };
  const started = new Date(Date.now() - 65_000).toISOString();
  const task = (id: number, title: string) => ({ id, ref: `AMB-T-${id}`, title, seq: 1 });
  const waiting = (id: number, title: string, fromRole?: number) => ({
    task: id, taskRef: `AMB-T-${id}`, title, ...(fromRole === undefined ? {} : { fromRole }),
  });

  /** A launch of four roles: the first with two at work and a seat free, the second with nobody at
   *  work and tasks waiting, the third with nothing, and the fourth, held, with one at work and a seat
   *  free. */
  const busy = (): AutomationLaunchStateDto => launchOf([
    {
      ...launchRole(12, "Bob", [
        liveRun(31, { role: 12, task: task(7, "Fix the search filter"), stepName: "write the tests", stepBy: "ai", roleStartedAt: started,
          passes: [
            { fromRole: 12, toRole: 13, task: 8, taskRef: "AMB-T-8", taskTitle: "Review the filter", current: true },
            { fromRole: 12, toRole: 14, task: 2, taskRef: "AMB-T-2", taskTitle: "Earlier", current: false },
          ] }),
        liveRun(32, { role: 12, task: task(9, "Tidy the logs"), stepName: "pick an option", interactive: true, stepBy: "ai", cleanRoom: true,
          roleStartedAt: started }),
      ], 3),
      icon: "seed-bob",
    },
    {
      ...launchRole(13, "Carol", [], 1),
      waiting: 5,
      firstWaiting: [waiting(8, "Review the filter", 12), waiting(10, "Check the docs"), waiting(11, "Read the plan")],
    },
    launchRole(14, "山田", [], 2),
    { ...launchRole(15, "さくら", [liveRun(33, { role: 15, task: task(20, "Draw the icon"), stepName: "sketch", roleStartedAt: started })], 2), held: true },
  ]);

  it("draws a desk per role with a task, in the order they are defined in, and the rest on the bar with their headcount", async () => {
    launched = busy();
    await pane(FRONT, { launch: 5 });
    expect(desks().map((one) => one.dataset.role)).toEqual(["12", "13", "15"]);
    expect(idle().map((one) => [one.dataset.role, one.textContent])).toEqual([
      ["14", `山田${tf("auto.run.roles.headcount", { n: 2 })}`],
    ]);
    expect(idle()[0]!.querySelector("svg.identicon"), "a role on the bar is drawn by its seed").not.toBeNull();
    expect(container.querySelector(".runroles__idlecount")?.textContent).toBe(tf("auto.run.roles.idle", { n: 1 }));
    expect(container.querySelector(".slot__views"), "the room offers cards or a list").toBeNull();
  });

  describe("in rows", () => {
    /** How wide the room is inside, and what would tell the pane it changed size. */
    let width = 0;
    let resized: (() => void)[] = [];
    beforeEach(() => {
      width = 0;
      resized = [];
      vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockImplementation(function (this: HTMLElement) {
        return this.classList.contains("runroles__room") ? width : 0;
      });
      vi.stubGlobal("ResizeObserver", class {
        constructor(on: () => void) { resized.push(on); }
        observe() {}
        disconnect() {}
      });
    });
    afterEach(() => {
      vi.restoreAllMocks();
      vi.unstubAllGlobals();
    });
    const list = () => container.querySelector<HTMLElement>(".runroles__desks")!;
    const order = () => desks().map((one) => one.dataset.role);
    const perRow = () => list().style.getPropertyValue("--runroles-columns");
    /** The launch `busy` with the role `role` changed by `change`. */
    const changed = (role: number, change: (one: AutomationLaunchRoleStateDto) => AutomationLaunchRoleStateDto) =>
      ({ ...busy(), roles: busy().roles.map((one) => (one.role === role ? change(one) : one)) });
    const noTask = (one: AutomationLaunchRoleStateDto) => ({ ...one, runs: [], underWay: 0, waiting: 0, firstWaiting: [] });
    // The desks are drawn again as the run in front moves; each draw here is one, on the same pane.
    let step = 0;
    const draw = () => pane({ ...FRONT, step: `step ${++step}` }, { launch: 5 });

    it("stands the desks in one list, in rows as many to a row as the width holds, each row as tall as its tallest", async () => {
      width = 640;
      launched = busy();
      await pane(FRONT, { launch: 5 });
      expect(list().tagName, "one list, not a list per column").toBe("UL");
      expect(container.querySelectorAll(".runroles__desks"), "one grid for all the desks").toHaveLength(1);
      expect([...list().children].map((one) => one.classList.contains("runroles__desk")), "every desk straight in it").toEqual([true, true, true]);
      expect(order(), "in the order the roles are defined in").toEqual(["12", "13", "15"]);
      expect(perRow()).toBe("2");
    });

    it("puts a desk that comes at the end, moving no other", async () => {
      width = 640;
      launched = changed(12, noTask);
      await pane(FRONT, { launch: 5 });
      expect(order()).toEqual(["13", "15"]);
      launched = busy();
      await draw();
      expect(order(), "Bob, defined first, comes last").toEqual(["13", "15", "12"]);
      launched = changed(14, (one) => ({ ...one, waiting: 1, firstWaiting: [{ task: 3, taskRef: "AMB-T-3", title: "Plan" }] }));
      await draw();
      expect(order()).toEqual(["13", "15", "12", "14"]);
    });

    it("puts the desks that come at once at the end in the order their roles are defined in", async () => {
      width = 640;
      launched = { ...busy(), roles: busy().roles.map((one) => (one.role === 15 ? one : noTask(one))) };
      await pane(FRONT, { launch: 5 });
      expect(order()).toEqual(["15"]);
      launched = busy();
      await draw();
      expect(order()).toEqual(["15", "12", "13"]);
    });

    it("takes out a desk that goes, the desks after it each moving up one place", async () => {
      width = 640;
      launched = changed(12, noTask);
      await pane(FRONT, { launch: 5 });
      launched = busy();
      await draw();
      expect(order()).toEqual(["13", "15", "12"]);
      launched = changed(13, noTask);
      await draw();
      expect(order()).toEqual(["15", "12"]);
      launched = busy();
      await draw();
      expect(order(), "a desk come back is put at the end, not where it stood").toEqual(["15", "12", "13"]);
    });

    it("moves no desk for what its seats are doing", async () => {
      width = 640;
      launched = changed(12, noTask);
      await pane(FRONT, { launch: 5 });
      launched = busy();
      await draw();
      launched = changed(15, (one) => ({ ...one, held: false, runs: [liveRun(33, { role: 15, interactive: true })] }));
      await draw();
      expect(order()).toEqual(["13", "15", "12"]);
    });

    it("stands the desks as they stood on a pane whose project was left and come back to", async () => {
      width = 640;
      launched = changed(12, noTask);
      await pane(FRONT, { launch: 5 });
      launched = busy();
      await draw();
      expect(order()).toEqual(["13", "15", "12"]);
      // Taken down and put up again, as leaving its project and coming back does.
      act(() => root.unmount());
      root = createRoot(container);
      await pane(FRONT, { launch: 5 });
      expect(order()).toEqual(["13", "15", "12"]);
    });

    it("on coming back, takes out the desks gone meanwhile and puts those come at the end, in the order their roles are defined in", async () => {
      width = 640;
      launched = changed(12, noTask);
      await pane(FRONT, { launch: 5 });
      launched = busy();
      await draw();
      expect(order()).toEqual(["13", "15", "12"]);
      act(() => root.unmount());
      // While the project is left, Carol runs out of tasks and role 14 takes one.
      const away = changed(14, (one) => ({ ...one, waiting: 1, firstWaiting: [{ task: 3, taskRef: "AMB-T-3", title: "Plan" }] }));
      launched = { ...away, roles: away.roles.map((one) => (one.role === 13 ? noTask(one) : one)) };
      root = createRoot(container);
      await pane(FRONT, { launch: 5 });
      expect(order(), "Carol taken out, role 14 at the end").toEqual(["15", "12", "14"]);
    });

    it("stands the desks as they stood on a pane turned to its terminal and back", async () => {
      width = 640;
      launched = changed(12, noTask);
      await pane(FRONT, { launch: 5 });
      launched = busy();
      await draw();
      expect(order()).toEqual(["13", "15", "12"]);
      // The pane's own run's seat turns it; another seat would go to that run's pane instead.
      await act(async () => container.querySelector<HTMLButtonElement>('button.runseat[data-run="31"]')!.click());
      expect(shown()).toBeNull();
      await act(async () => toRoles());
      expect(order()).toEqual(["13", "15", "12"]);
    });

    it("stands the desks in the order the roles are defined in once the launch is forgotten", async () => {
      width = 640;
      launched = changed(12, noTask);
      await pane(FRONT, { launch: 5 });
      launched = busy();
      await draw();
      act(() => root.unmount());
      forgetDeskOrdersBut([]);
      root = createRoot(container);
      await pane(FRONT, { launch: 5 });
      expect(order()).toEqual(["12", "13", "15"]);
    });

    it("changes how many stand in a row as the pane's width changes, never their order", async () => {
      width = 640;
      launched = changed(12, noTask);
      await pane(FRONT, { launch: 5 });
      launched = busy();
      await draw();
      width = 400;
      await act(async () => resized.forEach((on) => on()));
      expect([perRow(), ...order()]).toEqual(["1", "13", "15", "12"]);
      width = 1300;
      await act(async () => resized.forEach((on) => on()));
      expect(perRow(), "no more to a row than there are roles").toBe("4");
      expect(order()).toEqual(["13", "15", "12"]);
    });

    // jsdom lays nothing out and cannot animate, so the places are drawn here: two to a row, 320 wide,
    // each row as tall as its tallest desk, and nothing at all while the pane is out of sight.
    describe("as they move", () => {
      /** Whether the pane is in sight, and how tall each role's desk would be (100 where not said). */
      let seen = true;
      let tall = new Map<string, number>();
      /** What was animated, as the role of the desk and whether it slid or faded in or out. */
      let moved: [string | undefined, string][] = [];
      const placeOf = (el: HTMLElement) => {
        const row = [...el.parentElement!.querySelectorAll<HTMLElement>(":scope > .runroles__desk:not([data-leaving])")];
        const i = row.indexOf(el);
        const rowTall = (r: number) => Math.max(...row.slice(r * 2, r * 2 + 2).map((one) => tall.get(one.dataset.role ?? "") ?? 100));
        let y = 0;
        for (let r = 0; r < Math.floor(i / 2); r++) y += rowTall(r);
        return { x: (i % 2) * 320, y, w: 320, h: rowTall(Math.floor(i / 2)) };
      };
      const place = (pick: (at: { x: number; y: number; w: number; h: number }) => number) => function (this: HTMLElement) {
        return seen && this.classList.contains("runroles__desk") && !this.hasAttribute("data-leaving") ? pick(placeOf(this)) : 0;
      };
      beforeEach(() => {
        seen = true;
        tall = new Map();
        moved = [];
        vi.spyOn(HTMLElement.prototype, "offsetParent", "get").mockImplementation(() => (seen ? document.body : null));
        vi.spyOn(HTMLElement.prototype, "offsetLeft", "get").mockImplementation(place((at) => at.x));
        vi.spyOn(HTMLElement.prototype, "offsetTop", "get").mockImplementation(place((at) => at.y));
        vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockImplementation(place((at) => at.w));
        vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(place((at) => at.h));
        Object.defineProperty(Element.prototype, "animate", {
          configurable: true,
          writable: true,
          value(this: HTMLElement, frames: Keyframe[]) {
            const [from, to] = frames;
            moved.push([this.dataset.role, "transform" in from! ? "slide" : to!.opacity === 0 ? "fade out" : "fade in"]);
            return { onfinish: null };
          },
        });
      });
      afterEach(() => {
        delete (Element.prototype as { animate?: unknown }).animate;
      });
      /** A pane standing the desks 13, 15, 12, drawn twice so that their places are read. */
      const standing = async () => {
        width = 640;
        launched = changed(12, noTask);
        await pane(FRONT, { launch: 5 });
        launched = busy();
        await draw();
        expect(order()).toEqual(["13", "15", "12"]);
        moved = [];
      };

      it("fades a desk that comes in at the end, sliding no other", async () => {
        width = 640;
        launched = changed(12, noTask);
        await pane(FRONT, { launch: 5 });
        expect(moved, "the desks of the first draw stand still").toEqual([]);
        launched = busy();
        await draw();
        expect(moved).toEqual([["12", "fade in"]]);
      });

      it("slides only the desks after one that goes, and fades the one gone where it stood", async () => {
        await standing();
        launched = changed(13, noTask);
        await draw();
        expect(moved).toEqual([["15", "slide"], ["12", "slide"], ["13", "fade out"]]);
        const ghost = container.querySelector<HTMLElement>(".runroles__desk[data-leaving]")!;
        expect([ghost.dataset.role, ghost.style.left, ghost.style.top]).toEqual(["13", "0px", "0px"]);
      });

      it("slides no desk before one that goes", async () => {
        await standing();
        launched = changed(15, noTask);
        await draw();
        expect(moved).toEqual([["12", "slide"], ["15", "fade out"]]);
        const ghost = container.querySelector<HTMLElement>(".runroles__desk[data-leaving]")!;
        expect([ghost.dataset.role, ghost.style.left, ghost.style.top]).toEqual(["15", "320px", "0px"]);
      });

      it("slides no other desk when one grows taller", async () => {
        await standing();
        tall.set("13", 180);
        await draw();
        expect(placeOf(desks()[2]!).y, "the desk in the next row stands lower").toBe(180);
        expect(moved).toEqual([]);
      });

      it("slides nothing on the first draw in sight after a draw out of sight", async () => {
        await standing();
        seen = false;
        await draw();
        seen = true;
        launched = changed(13, noTask);
        await draw();
        expect(moved, "the places read out of sight were kept").toEqual([]);
        launched = { ...busy(), roles: busy().roles.map((one) => (one.role === 12 ? one : noTask(one))) };
        await draw();
        expect(moved, "the desks move again once their places were read in sight").toEqual([["12", "slide"], ["15", "fade out"]]);
      });
    });
  });

  it("heads a desk with the role, how many are at work of its headcount, a square per seat and its menu", async () => {
    launched = busy();
    await pane(FRONT, { launch: 5 });
    const bob = desks()[0]!;
    expect(bob.querySelector(".runroles__head > svg.identicon")).not.toBeNull();
    expect(bob.querySelector(".runroles__name")?.textContent).toBe("Bob");
    expect(bob.querySelector(".runroles__staff")?.textContent).toBe("2 / 3");
    expect(bob.querySelector(".runroles__staff")?.getAttribute("title"), "said whole on hover").toBe(tf("auto.run.roles.staff", { n: 2, m: 3 }));
    expect([...bob.querySelectorAll<HTMLElement>(".runroles__squares > i")].map((one) => one.dataset.state ?? "free"))
      .toEqual(["on", "asks", "free"]);
    const more = bob.querySelector<HTMLButtonElement>(".runroles__more")!;
    expect([more.getAttribute("aria-haspopup"), more.getAttribute("aria-label")]).toEqual(["dialog", tf("auto.run.roles.menu", { name: "Bob" })]);
    expect(bob.querySelector(".runroles__held"), "a role taking tasks says it stops").toBeNull();
    expect(bob.querySelector(".runroles__rank"), "a place where the launch ranks no role").toBeNull();
  });

  it("says no place in the launch's ranking on a desk's head even where the launch ranks its roles", async () => {
    launched = { ...busy(), prioritized: true, roles: busy().roles.map((one, at) => ({ ...one, priority: at + 1 })) };
    await pane(FRONT, { launch: 5 });
    expect(desks().length).toBeGreaterThan(0);
    for (const desk of desks()) {
      expect(desk.querySelector(".runroles__rank")).toBeNull();
      expect(desk.querySelector(".runroles__name + .runroles__staff"), "its count follows its name").not.toBeNull();
    }
  });

  it("counts no failed or paused seat as at work, and frames a failed seat's square in the stop colour", async () => {
    launched = launchOf([launchRole(12, "Bob", [
      liveRun(31, { role: 12, status: "failed" }),
      liveRun(32, { role: 12, status: "paused" }),
      liveRun(33, { role: 12 }),
    ], 3)]);
    await pane(FRONT, { launch: 5 });
    const bob = desks()[0]!;
    expect(bob.querySelector(".runroles__staff")?.textContent).toBe("1 / 3");
    expect([...bob.querySelectorAll<HTMLElement>(".runroles__squares > i")].map((one) => one.dataset.state ?? "free"))
      .toEqual(["failed", "free", "on"]);
  });

  it("says each seat at work, marks the one that may wait for a person, and the role it passed a task on to", async () => {
    launched = busy();
    await pane(FRONT, { launch: 5 });
    const bob = desks()[0]!;
    expect(bob.dataset.state, "a desk with a seat that may wait is not marked").toBe("asks");
    const [first, second] = [...bob.querySelectorAll<HTMLElement>("button.runseat")];
    expect(first!.querySelector(".runseat__task")?.textContent).toBe("AMB-T-7 Fix the search filter");
    // The run's number and its step are the seat's, under its task: nothing over the pane says them.
    // After the step, the badge of who carries it out.
    expect(first!.querySelector(".runseat__step")?.textContent).toBe(`#31\u3000write the tests${t("auto.step.byAi")}`);
    expect(first!.querySelector(".runseat__step .stepbadge")?.className).toBe("stepbadge stepbadge--ai");
    expect(first!.querySelector(".runseat__run")?.textContent).toBe("#31");
    expect([...first!.querySelectorAll(".runseat__hand")].map((one) => one.textContent), "only this round's passes are said")
      .toEqual([tf("auto.run.roles.handsTo", { role: "Carol" })]);
    expect(first!.querySelector(".runseat__time")?.textContent).toBe(tf("face.elapsed", { time: minutesOf(65_000) }));
    expect(first!.querySelector(".runroles__pulse")?.getAttribute("aria-label")).toBe(t("auto.run.roles.working"));

    // Another seat's step that may wait for a person is read off its own row.
    expect(second!.dataset.state).toBe("asks");
    expect(second!.querySelector(".runseat__chip")?.textContent).toBe(t("auto.run.roles.asks"));
    // A step run in a clean room is still an AI's, its badge with a lock, said on hover.
    expect(second!.querySelector(".runseat__step .stepbadge")?.className).toBe("stepbadge stepbadge--ai stepbadge--clean");
    expect(second!.querySelector(".runseat__step .stepbadge")?.getAttribute("title")).toBe(t("auto.step.cleanRoom"));
    expect(second!.querySelector(".runseat__time"), "a seat that may wait counted its time").toBeNull();
    expect(second!.querySelector(".runroles__pulse"), "a seat that may wait has the dot").toBeNull();

    // A free seat has no row: the squares in the head say it.
    expect(bob.querySelectorAll(".runroles__seats > li")).toHaveLength(2);
  });

  it("counts the tasks waiting for a role, the first of them and how many more, and says which was passed on", async () => {
    launched = busy();
    await pane(FRONT, { launch: 5 });
    const carol = desks()[1]!;
    expect(carol.querySelector(".runroles__staff")?.textContent).toBe("0 / 1");
    expect(carol.querySelectorAll("button.runseat")).toHaveLength(0);
    expect(carol.querySelector(".runroles__seats"), "a role with no seat at work drew its free seats").toBeNull();
    const head = carol.querySelector(".runroles__stackhead")!;
    expect(head.textContent).toBe(tf("auto.run.roles.waiting", { n: 5 }));
    expect(head.querySelector("b")?.textContent).toBe("5");
    const lines = [...carol.querySelectorAll<HTMLElement>(".runroles__waiting")];
    expect(lines.map((one) => one.textContent)).toEqual([
      `AMB-T-8 Review the filter\u3000${tf("auto.run.roles.from", { role: "Bob" })}`,
      tf("auto.run.roles.more", { n: 4 }),
    ]);
    expect(lines.map((one) => one.dataset.from ?? null)).toEqual(["true", null]);
  });

  it("names the one task waiting for a role and says no more", async () => {
    launched = launchOf([{ ...launchRole(13, "Carol", [], 1), waiting: 1, firstWaiting: [waiting(8, "Review the filter")] }]);
    await pane(FRONT, { launch: 5 });
    expect([...desks()[0]!.querySelectorAll(".runroles__waiting")].map((one) => one.textContent)).toEqual([
      "AMB-T-8 Review the filter",
    ]);
  });

  it("says a held role stops after the task, on its head and its seats at work", async () => {
    launched = busy();
    await pane(FRONT, { launch: 5 });
    const sakura = desks()[2]!;
    expect(sakura.dataset.held).toBe("true");
    expect(sakura.querySelector(".runroles__held")?.textContent).toBe(t("auto.run.roles.held"));
    expect(sakura.querySelector("button.runseat .runseat__last")?.textContent).toBe(t("auto.run.roles.lastTask"));
    expect(desks()[0]!.querySelector(".runseat__last"), "a role taking tasks said it stops").toBeNull();
  });

  it("says on a seat whose run is on an older version which one it switches to from its next round", async () => {
    launched = {
      ...launchOf([launchRole(12, "Bob", [liveRun(31, { role: 12, version: 2 }), liveRun(32, { role: 12, version: 3 })], 2)]),
      version: 3,
    };
    await pane(FRONT, { launch: 5 });
    const [older, newest] = seats();
    expect(older!.querySelector(".runseat__next")?.textContent).toBe(tf("auto.run.roles.nextVersion", { version: 3 }));
    expect(newest!.querySelector(".runseat__next"), "a run on the newest version said it switches").toBeNull();
  });

  it("puts no held chip on the desks while the whole launch is paused, but on a role held on its own", async () => {
    launched = { ...busy(), status: "paused" };
    await pane(FRONT, { launch: 5 });
    expect(desks().map((one) => one.dataset.held ?? null)).toEqual([null, null, "true"]);
    expect(desks().map((one) => one.querySelector(".runroles__held") !== null)).toEqual([false, false, true]);
    expect(desks()[0]!.querySelector(".runroles__staff")?.textContent, "the count is shown whole").toBe("2 / 3");
  });

  it("says beside a role on the bar how many of its tasks wait for a person, and nothing to press", async () => {
    const went: string[] = [];
    launched = launchOf([
      { ...launchRole(14, "山田", [], 2), awaitsPerson: AWAITS },
      launchRole(17, "Bob", [], 1),
    ]);
    await pane(null, {
      launch: 5,
      nav: {
        openDimension: (project, dimension) => went.push(`dimension ${project}:${dimension}`),
        selectDecision: (id) => went.push(`decision ${id}`),
        selectTask: (id) => went.push(`task ${id}`),
      },
    });
    const [yamada, bob] = idle();
    const count = (one: HTMLElement) => one.querySelector<HTMLElement>(".runroles__awaits");
    expect(yamada!.textContent).toBe(
      `山田${tf("auto.run.roles.headcount", { n: 2 })}${tf("auto.run.roles.awaitsPerson", { n: 3 })}`,
    );
    expect(count(bob!), "a role nothing waits on a person for said more").toBeNull();
    // Neither the tasks one by one nor what holds each back is listed.
    expect(container.querySelector(".slot__held")).toBeNull();
    expect(count(yamada!)!.tagName, "only the count, not a button").toBe("SPAN");
    expect(container.querySelector(".runroles__idle button")).toBeNull();
    act(() => count(yamada!)!.click());
    expect(went, "pressing the count goes nowhere").toEqual([]);
  });

  it("says beside a role on the bar how many pending starts wait for it and when a trigger next starts it, in their colours", async () => {
    const day = new Date();
    const soon = new Date(day.getFullYear(), day.getMonth(), day.getDate(), 23, 58).toISOString();
    const later = new Date(day.getFullYear(), day.getMonth(), day.getDate() + 3, 9, 0).toISOString();
    const trigger = (roleId: number, nextAt: string, over: Partial<AutomationTriggerRowDto> = {}): AutomationTriggerRowDto => ({
      projectId: 1, projectName: "P", automationId: 3, automationName: "Nightly", roleId,
      trigger: { id: roleId, enabled: true, name: "Every hour", when: { kind: "every", minutes: 60 }, task: { kind: "asked" }, values: [], nextAt },
      startsOnTime: true, pending: 0, atRunLimit: false, metWhileHeld: false, ...over,
    });
    launched = launchOf([
      launchRole(14, "山田", [], 1),
      { ...launchRole(15, "佐藤", [], 1), waiting: 1, firstWaiting: [{ pendingStart: 5, trigger: "Every hour", title: "" }] },
      { ...launchRole(16, "さくら", [], 2), waiting: 1, firstWaiting: [{ pendingStart: 6, trigger: "Every hour", title: "" }] },
      launchRole(17, "Bob", [], 1),
      launchRole(18, "Carol", [], 1),
    ]);
    triggers = {
      rows: [
        trigger(14, soon),
        trigger(16, later),
        trigger(17, soon, { startsOnTime: false }),
        trigger(18, soon, { held: { kind: "paused" } }),
        trigger(14, soon, { automationId: 4 }),
      ],
      projects: [],
      tally: { on: 4, paused: 1, off: 0, pending: 2, metWhileHeld: 0 },
    };
    await pane(null, { launch: 5 });
    const sep = t("auto.run.roles.idleSep");
    const next = (at: string) => tf("auto.run.roles.idleNext", { at: nextAtShort(at) });
    const pending = (n: number) => tf("auto.run.roles.idlePending", { n });
    const headcount = (n: number) => tf("auto.run.roles.headcount", { n });
    expect(idle().map((one) => [one.dataset.role, one.textContent])).toEqual([
      ["14", `山田${headcount(1)}${sep}${next(soon)}`],
      ["15", `佐藤${headcount(1)}${sep}${pending(1)}`],
      ["16", `さくら${headcount(2)}${sep}${pending(1)}${sep}${next(later)}`],
      ["17", `Bob${headcount(1)}`],
      ["18", `Carol${headcount(1)}`],
    ]);
    expect(desks(), "a role waiting on pending starts alone is no desk").toHaveLength(0);
    const sakura = idle()[2]!;
    expect(sakura.querySelector(".runroles__idlepending")?.textContent).toBe(pending(1));
    expect(sakura.querySelector(".runroles__idlenext")?.getAttribute("title"), "the day and the time in full on hover")
      .toBe(tf("auto.run.roles.idleNext", { at: nextAtLabel(later) }));
    expect(container.querySelector(".runroles__idle button")).toBeNull();
  });

  it("keeps the bar under the desks, in the room they scroll in, however many roles it holds", async () => {
    launched = launchOf([
      launchRole(12, "Bob", [liveRun(31, { role: 12 })], 2),
      ...Array.from({ length: 9 }, (_, at) => ({
        ...launchRole(20 + at, `Role ${at}`, [], 1),
        ...(at < 3 ? { awaitsPerson: { tasks: 15 + at * 5 } } : {}),
      })),
    ]);
    await pane(FRONT, { launch: 5 });
    const room = container.querySelector(".runroles__room")!;
    const bar = container.querySelector(".runroles__idle")!;
    expect(bar.parentElement, "the bar is in the room the desks scroll in, and takes none of their height").toBe(room);
    expect(room.firstElementChild?.classList.contains("runroles__desks"), "the desks stand over the bar").toBe(true);
    expect(room.lastElementChild, "the bar is the room's last, what its foot is kept for").toBe(bar);
    expect(idle()).toHaveLength(9);
    // One line each, its count of tasks waiting for a person on it.
    expect(idle().slice(0, 3).map((one) => one.querySelectorAll(".runroles__awaits").length)).toEqual([1, 1, 1]);
  });

  it("counts a role's tasks waiting for a person under its desk too", async () => {
    launched = launchOf([{ ...launchRole(12, "Bob", [liveRun(31, { role: 12 })], 2), awaitsPerson: AWAITS }]);
    await pane(FRONT, { launch: 5 });
    expect(desks()[0]!.querySelector(".runroles__stack .runroles__awaits")?.textContent)
      .toBe(tf("auto.run.roles.awaitsPerson", { n: 3 }));
  });

  it("counts a role's tasks stopped under its desk, by reference and title, and frames the desk in the stop colour", async () => {
    launched = launchOf([
      { ...launchRole(12, "Bob", [], 2), waiting: 1, firstWaiting: [waiting(152, "Write the boss theme")] },
      launchRole(13, "Carol", [], 1),
    ], [stoppedTask(150, "Write the stage 3 theme", 12), stoppedTask(151, "Write the title theme", 13)]);
    await pane(FRONT, { launch: 5 });
    // A role whose one task is stopped is a desk, not a role with no task.
    expect(desks().map((one) => [one.dataset.role, one.dataset.state])).toEqual([["12", "stop"], ["13", "stop"]]);
    const bob = desks()[0]!;
    expect([...bob.querySelectorAll(".runroles__stackhead")].map((one) => one.textContent)).toEqual([
      tf("auto.run.roles.waiting", { n: 1 }),
      tf("auto.run.roles.stoppedTasks", { n: 1 }),
    ]);
    expect([...bob.querySelectorAll(".runroles__waiting")].map((one) => one.textContent)).toEqual([
      "AMB-T-152 Write the boss theme",
      "AMB-T-150 Write the stage 3 theme",
    ]);
  });

  it("says on a seat of a paused launch whether it has stopped or stops after its task", async () => {
    launched = {
      ...launchOf([launchRole(12, "Bob", [
        liveRun(31, { role: 12, pauseBeforeNextTask: true }),
        liveRun(32, { role: 12, status: "paused" }),
        liveRun(33, { role: 12, waiting: true }),
      ], 3)]),
      status: "paused",
    };
    await pane(FRONT, { launch: 5 });
    const [working, stopped, idling] = seats();
    expect(working!.querySelector(".runseat__last")?.textContent).toBe(t("auto.run.roles.lastTask"));
    expect(stopped!.querySelector(".runseat__chip")?.textContent).toBe(t("auto.run.roles.stopped"));
    expect(stopped!.querySelector(".runseat__last")).toBeNull();
    // A seat waiting for something to turn up works no task: it is one the header counts as stopped.
    expect(idling!.querySelector(".runseat__chip")?.textContent).toBe(t("auto.run.roles.stopped"));
  });

  it("says on a seat that its run pauses once the action under way ends", async () => {
    launched = launchOf([launchRole(12, "Bob", [liveRun(31, { role: 12, pauseRequested: true }), liveRun(32, { role: 12 })], 2)]);
    await pane(FRONT, { launch: 5 });
    const [pausing, going] = seats();
    expect(pausing!.querySelector(".runseat__chip")?.textContent).toBe(t("auto.run.pausing"));
    expect(going!.querySelector(".runseat__chip")).toBeNull();
  });

  it("says no role has a task where none has, and nothing while the launch is read", async () => {
    launched = launchOf([launchRole(12, "Bob", [], 1)]);
    await pane(FRONT, { launch: 5 });
    expect(desks()).toHaveLength(0);
    expect(container.querySelector(".runroles__none")?.textContent).toBe(t("auto.run.roles.none"));

    launched = null;
    await pane({ ...FRONT, run: 34 }, { launch: 5 });
    expect(desks(), "a launch not read yet drew the run alone").toHaveLength(0);
    expect(container.querySelector(".runroles__none")).toBeNull();
  });
});

/// The role's "⋯": the headcount for this launch alone, and the role's own stop.
describe("a role's menu", () => {
  const FRONT: Say = {
    ...FAILED,
    run: 31,
    step: "write the tests",
    round: { role: 12, startedAt: Date.now() - 65_000 },
    state: { ...FAILED.state!, status: "running", word: "Running" },
  };
  const bob = (more: Partial<AutomationLaunchRoleStateDto> = {}) =>
    ({ ...launchRole(12, "Bob", [liveRun(31, { role: 12 }), liveRun(32, { role: 12 })], 3), ...more });
  const carol = () => launchRole(13, "Carol", [liveRun(33, { role: 13 })], 1);
  const more = (at: number) => desks()[at]!.querySelector<HTMLButtonElement>(".runroles__more");
  const panel = () => document.querySelector<HTMLElement>(".runmenu");
  const click = (el: HTMLElement) => act(async () => {
    el.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
    el.click();
    await new Promise((r) => setTimeout(r, 0));
  });
  const stepper = () => panel()!.querySelector<HTMLElement>(".stepper")!;
  const apply = () => panel()!.querySelector<HTMLButtonElement>(".menu__apply")!;
  const change = () => panel()!.querySelector(".menu__change");
  const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  const typeIn = (text: string) => act(() => {
    const box = stepper().querySelector("input")!;
    setValue.call(box, text);
    box.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const stepBy = (label: string) =>
    [...stepper().querySelectorAll("button")].find((one) => one.getAttribute("aria-label") === label)!;
  /** The pane drawn afresh on the launch as it now is: the desks are drawn again only when the run moves. */
  const again = async () => {
    act(() => root.unmount());
    root = createRoot(container);
    await pane(FRONT, { launch: 5 });
  };

  beforeEach(() => {
    for (const fn of Object.values(moves)) fn.mockClear();
  });

  it("opens one menu at a time, under the role's name, and closes it on a second press and on Escape", async () => {
    launched = launchOf([bob(), carol()]);
    await pane(FRONT, { launch: 5 });
    expect(more(0)!.getAttribute("aria-expanded")).toBe("false");
    await click(more(0)!);
    expect(more(0)!.getAttribute("aria-expanded")).toBe("true");
    expect([panel()!.getAttribute("role"), panel()!.getAttribute("aria-label")])
      .toEqual(["dialog", tf("auto.run.roles.menu", { name: "Bob" })]);
    expect(panel()!.querySelector(".menu__head")?.textContent).toBe("Bob");

    await click(more(1)!);
    expect(document.querySelectorAll(".runmenu"), "two menus open").toHaveLength(1);
    expect(panel()!.getAttribute("aria-label")).toBe(tf("auto.run.roles.menu", { name: "Carol" }));
    expect(more(0)!.getAttribute("aria-expanded")).toBe("false");

    await click(more(1)!);
    expect(panel()).toBeNull();

    await click(more(0)!);
    await act(async () => {
      document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      await new Promise((r) => setTimeout(r, 0));
    });
    expect(panel()).toBeNull();
    expect(document.activeElement, "Escape left the reader on nothing").toBe(more(0));
  });

  it("steps the headcount for this launch alone between 1 and the cap, writing it only on Apply, and leaves the menu open", async () => {
    launched = launchOf([bob()]);
    await pane(FRONT, { launch: 5 });
    await click(more(0)!);
    expect(panel()!.querySelector(".menu__label")?.textContent).toBe(t("auto.run.roles.menuHeadcount"));
    expect(stepper().getAttribute("aria-label")).toBe(tf("auto.run.roles.menuHeadcountOf", { name: "Bob" }));
    expect(stepper().classList.contains("stepper--s")).toBe(true);
    expect(stepper().querySelector("input")?.value).toBe("3");
    expect(panel()!.querySelector(".menu__hint")?.textContent).toBe(tf("auto.run.roles.menuDefined", { n: 3 }));
    expect(panel()!.querySelector(".menu__help")?.textContent).toBe(t("auto.run.roles.menuHelp"));
    expect(panel()!.querySelector(".menu__reset"), "a link back to where it already is").toBeNull();

    expect(apply().textContent).toBe(t("auto.run.roles.menuApply"));
    expect(apply().disabled, "Apply on the launch's own headcount").toBe(true);
    expect(change()).toBeNull();

    await click(stepBy(t("auto.side.headcountMore")));
    await click(stepBy(t("auto.side.headcountMore")));
    expect(moves.set, "a step reached the launch").not.toHaveBeenCalled();
    expect(stepper().querySelector("input")?.value).toBe("5");
    expect(change()?.textContent).toBe(tf("auto.run.roles.menuChange", { from: 3, to: 5 }));
    expect(apply().disabled).toBe(false);

    await click(apply());
    expect(moves.set).toHaveBeenCalledTimes(1);
    expect(moves.set).toHaveBeenCalledWith(5, 12, 5);
    expect(panel()).not.toBeNull();

    launched = launchOf([bob({ headcount: 10 })]);
    await again();
    await click(more(0)!);
    expect(stepBy(t("auto.side.headcountMore")).disabled).toBe(true);
    launched = launchOf([bob({ headcount: 1 })]);
    await again();
    await click(more(0)!);
    expect(stepBy(t("auto.side.headcountLess")).disabled).toBe(true);
  });

  it("takes a typed headcount, writes it only on Apply, and cannot apply one out of the bounds", async () => {
    launched = launchOf([bob()]);
    await pane(FRONT, { launch: 5 });
    await click(more(0)!);
    const box = stepper().querySelector("input")!;
    act(() => box.focus());
    for (const text of ["7", "11", "abc", ""]) {
      typeIn(text);
      expect(moves.set, text).not.toHaveBeenCalled();
      if (text === "7") {
        expect(apply().disabled).toBe(false);
        expect(change()?.textContent).toBe(tf("auto.run.roles.menuChange", { from: 3, to: 7 }));
      } else {
        expect(apply().disabled, text).toBe(true);
        expect(change(), text).toBeNull();
      }
    }
    typeIn("8");
    await click(apply());
    expect(moves.set).toHaveBeenCalledTimes(1);
    expect(moves.set).toHaveBeenCalledWith(5, 12, 8);
  });

  it("says Applying while the write is on its way, and cannot be pressed again", async () => {
    let done = () => {};
    moves.set.mockImplementationOnce(() => new Promise<void>((r) => { done = r; }));
    launched = launchOf([bob()]);
    await pane(FRONT, { launch: 5 });
    await click(more(0)!);
    await click(stepBy(t("auto.side.headcountMore")));
    await click(apply());
    expect(apply().textContent).toBe(t("auto.run.roles.menuApplying"));
    expect(apply().disabled).toBe(true);
    await click(apply());
    expect(moves.set).toHaveBeenCalledTimes(1);
    await act(async () => {
      done();
      await new Promise((r) => setTimeout(r, 0));
    });
    expect(apply().textContent).toBe(t("auto.run.roles.menuApply"));
  });

  it("offers the default headcount back where this launch has another", async () => {
    launched = launchOf([bob({ headcount: 5 })]);
    await pane(FRONT, { launch: 5 });
    await click(more(0)!);
    const reset = panel()!.querySelector<HTMLButtonElement>(".menu__reset")!;
    expect(reset.textContent).toBe(t("auto.run.roles.menuReset"));
    expect(panel()!.querySelector(".menu__hint")?.textContent).toBe(tf("auto.run.roles.menuDefined", { n: 3 }));
    await click(reset);
    expect(moves.reset).toHaveBeenCalledWith(5, 12);
    expect(stepper().querySelector("input")?.value, "the box kept the launch's number").toBe("3");
  });

  it("stops the role after its tasks, or resumes it, and closes", async () => {
    launched = launchOf([bob()]);
    await pane(FRONT, { launch: 5 });
    await click(more(0)!);
    const stop = panel()!.querySelector<HTMLButtonElement>(".menu__item")!;
    expect(stop.querySelector(".menu__title")?.textContent).toBe(t("auto.run.roles.held"));
    expect(stop.querySelector(".menu__desc")?.textContent).toBe(t("auto.run.roles.holdHelp"));
    await click(stop);
    expect(moves.hold).toHaveBeenCalledWith(5, 12);
    expect(panel()).toBeNull();

    launched = launchOf([bob({ held: true })]);
    await again();
    await click(more(0)!);
    const resume = panel()!.querySelector<HTMLButtonElement>(".menu__item")!;
    expect(resume.querySelector(".menu__title")?.textContent).toBe(t("auto.launch.resume"));
    expect(resume.querySelector(".menu__desc")?.textContent).toBe(t("auto.run.roles.releaseHelp"));
    await click(resume);
    expect(moves.release).toHaveBeenCalledWith(5, 12);
  });

  it("cannot stop a role while the whole launch is paused, and says why", async () => {
    launched = { ...launchOf([bob()]), status: "paused" };
    await pane(FRONT, { launch: 5 });
    await click(more(0)!);
    const stop = panel()!.querySelector<HTMLButtonElement>(".menu__item")!;
    expect(stop.getAttribute("aria-disabled")).toBe("true");
    expect(stop.querySelector(".menu__desc")?.textContent).toBe(t("auto.run.roles.pausedHelp"));
    await click(stop);
    expect(moves.hold).not.toHaveBeenCalled();
  });

  it("has no menu on a launch that has ended", async () => {
    launched = { ...launchOf([bob()]), status: "ended" };
    await pane(FRONT, { launch: 5 });
    expect(more(0)).toBeNull();
  });

  it("says in the heed colour a cut still to let seats go, and a headcount other than the default nowhere on the desk", async () => {
    launched = launchOf([bob()]);
    await pane(FRONT, { launch: 5 });
    expect(desks()[0]!.querySelector(".runroles__notes"), "an ordinary role said something").toBeNull();

    launched = launchOf([bob({ headcount: 1, underWay: 2, toLetGo: 1 })]);
    await again();
    const notes = desks()[0]!.querySelector(".runroles__notes")!;
    expect(notes.textContent).toBe(tf("auto.run.roles.letGo", { u: 2, n: 1, k: 1 }));

    launched = launchOf([bob({ headcount: 1, underWay: 2, toLetGo: 1, held: true })]);
    await again();
    expect(desks()[0]!.querySelector(".runroles__notes"), "a stopped role said a cut").toBeNull();

    launched = launchOf([bob({ headcount: 5 })]);
    await again();
    expect(desks()[0]!.querySelector(".runroles__notes"), "a headcount for this launch alone is the menu's to say").toBeNull();
  });

  it("says quietly, in one line with the limit, that a role waits for the run limit", async () => {
    launched = { ...launchOf([bob({ waiting: 2, atRunLimit: true })]), runLimit: 2 };
    await pane(FRONT, { launch: 5 });
    const line = desks()[0]!.querySelector(".runroles__notes .runroles__atlimit")!;
    expect(line.textContent).toBe(tf("auto.run.roles.atRunLimit", { n: 2 }));
    expect(line.getAttribute("role")).toBe("status");
    expect(desks()[0]!.querySelector(".runroles__letgo")).toBeNull();

    launched = { ...launchOf([bob({ waiting: 2 })]), runLimit: 2 };
    await again();
    expect(desks()[0]!.querySelector(".runroles__notes"), "a role with room said it waits").toBeNull();
  });
});

describe("desksOf", () => {
  const FRONT: Say = { ...FAILED, run: 5, interactive: true, state: { ...FAILED.state!, status: "running", word: "Running" } };

  it("makes a desk of a role with a run in a seat, a task waiting or a task stopped, and puts the rest on the bar", () => {
    const got = desksOf(launchOf([
      launchRole(1, "A", [liveRun(4)], 2),
      launchRole(2, "B", [], 3),
      { ...launchRole(3, "C", [], 1), waiting: 1, firstWaiting: [{ task: 9, taskRef: "AMB-T-9", title: "T", fromRole: 1 }] },
      { ...launchRole(4, "D", [liveRun(6), liveRun(7)], 1), icon: "seed" },
      launchRole(5, "E", [], 1),
    ], [stoppedTask(11, "S", 5), { kind: "awaits_person", task: 12, taskRef: "AMB-T-12", title: "W", role: 1, run: 4 }]), FRONT);
    expect(got.desks.map((one) => [one.role, one.icon, one.seats.map((seat) => seat.run), one.waiting, one.stopped])).toEqual([
      [1, null, [4], 0, []],
      [3, null, [], 1, []],
      [4, "seed", [6, 7], 0, []],
      [5, null, [], 0, [{ ref: "AMB-T-11", title: "S" }]],
    ]);
    expect(got.desks[1]!.first).toEqual([{ key: "task-9", ref: "AMB-T-9", title: "T", from: "A" }]);
    expect(got.idle).toEqual([{ role: 2, name: "B", icon: null, headcount: 3, awaits: null, pending: 0 }]);
  });

  it("names the first pending start waiting by the trigger that wrote it and the title it hands on", () => {
    const got = desksOf(launchOf([
      {
        ...launchRole(1, "A", [liveRun(4)], 1),
        waiting: 2,
        firstWaiting: [{ pendingStart: 5, trigger: "Nightly check", title: "Issue 12" }, { pendingStart: 6, trigger: "Nightly check", title: "" }],
      },
    ], []), FRONT);
    expect(got.desks[0]!.first).toEqual([
      { key: "start-5", ref: "Nightly check", title: "Issue 12", from: null },
    ]);
  });

  it("puts a role whose only work is pending starts on the bar, counting them, and keeps one with a task among them or stopped a desk", () => {
    const starts = [{ pendingStart: 5, trigger: "Nightly check", title: "Issue 12" }];
    const got = desksOf(launchOf([
      { ...launchRole(1, "A", [], 1), waiting: 2, firstWaiting: [...starts, { pendingStart: 6, trigger: "Nightly check", title: "" }] },
      { ...launchRole(2, "B", [], 1), waiting: 2, firstWaiting: [...starts, { task: 9, taskRef: "AMB-T-9", title: "T" }] },
      { ...launchRole(3, "C", [], 1), waiting: 1, firstWaiting: starts },
      { ...launchRole(4, "D", [], 1), waiting: 1, firstWaiting: starts, held: true },
    ], [stoppedTask(11, "S", 3)]), FRONT);
    expect(got.idle.map((one) => [one.role, one.pending])).toEqual([[1, 2]]);
    expect(got.desks.map((one) => [one.role, one.waiting]), "a role stopped once its task is done keeps its desk and its menu")
      .toEqual([[2, 2], [3, 1], [4, 1]]);
  });

  it("numbers each desk by where its role is defined, counting the roles on the bar", () => {
    const got = desksOf(launchOf([
      launchRole(1, "A", [], 1),
      launchRole(2, "B", [liveRun(4)], 1),
      launchRole(3, "C", [], 1),
      launchRole(4, "D", [liveRun(5)], 1),
    ]), FRONT);
    expect(got.desks.map((one) => [one.role, one.order])).toEqual([[2, 1], [4, 3]]);
  });

  it("carries a role's tasks waiting for a person onto its desk or the bar, and nothing where none waits", () => {
    const got = desksOf(launchOf([
      { ...launchRole(1, "A", [], 2), awaitsPerson: AWAITS },
      { ...launchRole(2, "B", [liveRun(4)], 1), awaitsPerson: AWAITS },
      launchRole(3, "C", [], 1),
    ]), null);
    expect(got.idle.map((one) => [one.role, one.awaits])).toEqual([[1, AWAITS], [3, null]]);
    expect(got.desks.map((one) => [one.role, one.awaits])).toEqual([[2, AWAITS]]);
  });

  it("names the roles a seat's round passed a task on to once each, leaving out an earlier round's and a role gone", () => {
    const pass = (toRole: number | undefined, current: boolean) => ({ fromRole: 1, ...(toRole === undefined ? {} : { toRole }), current });
    const got = desksOf(launchOf([
      launchRole(1, "A", [liveRun(4, { passes: [pass(2, true), pass(2, true), pass(3, false), pass(99, true), pass(undefined, true)] })]),
      launchRole(2, "B", []),
      launchRole(3, "C", []),
    ]), FRONT);
    expect(got.desks[0]!.seats[0]!.to).toEqual(["B"]);
  });

  it("carries the newest saved version onto a seat whose run is on an older one, and nothing where it is on it or names none", () => {
    const got = desksOf({
      ...launchOf([launchRole(1, "A", [liveRun(4, { version: 1 }), liveRun(5, { version: 2 }), liveRun(6)])]),
      version: 2,
    }, FRONT);
    expect(got.desks[0]!.seats.map((seat) => [seat.run, seat.next])).toEqual([[4, 2], [5, null], [6, null]]);
  });

  it("carries the run limit onto the desk of a role that waits for it, and nothing onto the rest", () => {
    const got = desksOf({
      ...launchOf([
        { ...launchRole(1, "A", [liveRun(4)], 2), waiting: 1, atRunLimit: true },
        { ...launchRole(2, "B", [liveRun(5)], 1), waiting: 1 },
      ]),
      runLimit: 2,
    }, FRONT);
    expect(got.desks.map((one) => [one.role, one.atLimit])).toEqual([[1, 2], [2, null]]);
  });

  it("leaves the desks in the order the roles are defined in where the launch ranks them", () => {
    const roles = [
      { ...launchRole(1, "A", [liveRun(4)], 1), priority: 2 },
      { ...launchRole(2, "B", [liveRun(5)], 1), priority: 1 },
    ];
    const ranked = desksOf({ ...launchOf(roles), prioritized: true }, FRONT);
    expect(ranked.desks.map((one) => one.role)).toEqual([1, 2]);
  });

  it("draws the launch with no seat in front, every role on the bar while none has a task", () => {
    const got = desksOf(launchOf([launchRole(1, "A", [], 2), launchRole(2, "B", [], 1)]), null);
    expect(got.desks).toEqual([]);
    expect(got.idle.map((one) => [one.name, one.headcount])).toEqual([["A", 2], ["B", 1]]);
    // A seat arriving there is drawn off its own row alone, with no run in front to read it by.
    const seated = desksOf(launchOf([launchRole(1, "A", [liveRun(5)], 2)]), null);
    expect(seated.desks[0]!.seats[0]!.state).toBe("running");
  });
});

describe("runDesks", () => {
  const RUNNING: Say = {
    ...FAILED,
    task: { ref: "AMB-T-7", title: "Fix", seq: 1 },
    round: { role: 2, startedAt: 1000 },
    state: { ...FAILED.state!, status: "running", word: "Running" },
  };

  it("draws the run's role as a desk with the run its one seat, and the rest on the bar, in the order they are defined in", () => {
    const got = runDesks(RUNNING, [role(3, "C"), role(2, "B", 3, "seed"), role(1, "A"), role(9, "Elsewhere", 9)]);
    expect(got.desks).toEqual([{
      role: 2, order: 1, name: "B", icon: "seed", headcount: 1, held: false, heldAlone: false, waiting: 0, first: [], stopped: [], awaits: null, atLimit: null,
      control: null,
      seats: [{ run: 15, task: "AMB-T-7 Fix", step: "check", by: null, cleanRoom: false, state: "running", since: 1000, to: [], pausing: false, next: null }],
    }]);
    expect(got.idle.map((one) => [one.role, one.headcount])).toEqual([[3, null], [1, null]]);
  });

  it("draws a round under no role as one desk named after the automation, its roles on the bar", () => {
    const got = runDesks({ ...RUNNING, round: { role: null, startedAt: null } }, [role(2, "B"), role(3, "C")]);
    expect(got.desks.map((one) => [one.role, one.order, one.name])).toEqual([[null, 0, "Nightly"]]);
    expect(got.idle.map((one) => one.role)).toEqual([2, 3]);
  });

  it("draws a round under no role at its automation's one role, where it has only one, and leaves the bar empty", () => {
    const failed = runDesks({ ...RUNNING, round: { role: null, startedAt: null }, state: FAILED.state }, [role(2, "B")]);
    expect(failed.desks.map((one) => [one.role, one.name])).toEqual([[2, "B"]]);
    expect(failed.idle).toEqual([]);
  });

  it("draws no desk while the run waits for its next task, or once it is over", () => {
    expect(runDesks({ ...RUNNING, state: { ...RUNNING.state!, waiting: true } }, [role(2, "B")]).desks).toEqual([]);
    expect(runDesks({ ...RUNNING, state: { ...RUNNING.state!, status: "completed" } }, [role(2, "B")]).desks).toEqual([]);
  });

  it("says how the run stands on its seat", () => {
    const state = (run: Say) => runDesks(run, [role(2, "B")]).desks[0]!.seats[0]!.state;
    expect(state({ ...RUNNING, interactive: true })).toBe("asks");
    expect(state({ ...RUNNING, state: FAILED.state })).toBe("failed");
    expect(state({ ...RUNNING, state: { ...RUNNING.state!, status: "paused" } })).toBe("paused");
  });
});

describe("columnsOf and deskOrder", () => {
  const desk = (order: number) => runDesks(
    { ...FAILED, round: { role: order + 1, startedAt: null } },
    Array.from({ length: order + 1 }, (_, at) => role(at + 1, `R${at}`)),
  ).desks[0]!;

  it("holds as many desks to a row as fit 300px each with 12px between them, and never fewer than one", () => {
    expect([0, 299, 300, 611, 612, 923, 924].map(columnsOf)).toEqual([1, 1, 1, 1, 2, 2, 3]);
    expect(columnsOf(-24), "a room not laid out yet").toBe(1);
  });

  it("stands the desks of a pane that has stood none in the order their roles are defined in", () => {
    expect(deskOrder(null, [desk(4), desk(1), desk(2)]).map((one) => one.order)).toEqual([1, 2, 4]);
  });

  it("keeps the order the desks stood in, takes out those gone and puts those come at the end in the order defined", () => {
    // The desk defined `order`th is of the role `order` + 1; the desks stood before are of the roles
    // 5, 2 and 3, defined 4th, 1st and 2nd.
    const order = (ones: number[], before: (number | null)[] = [5, 2, 3]) => deskOrder(before, ones.map(desk)).map((one) => one.order);
    expect(order([1, 2, 4])).toEqual([4, 1, 2]);
    expect(order([2, 4]), "the one gone taken out, the one after it moved up").toEqual([4, 2]);
    expect(order([4, 3, 0, 2, 1]), "those come at once at the end in the order defined").toEqual([4, 1, 2, 0, 3]);
    expect(order([3, 1], [])).toEqual([1, 3]);
  });
});

describe("deskOrders", () => {
  it("keeps one order per launch, written over, and forgets every launch no longer going", () => {
    forgetDeskOrdersBut([]);
    expect(deskOrderOf(5)).toBeNull();
    keepDeskOrder(5, [13, 15]);
    keepDeskOrder(5, [15, 12]);
    keepDeskOrder(6, [null]);
    expect(deskOrderOf(5)).toEqual([15, 12]);
    forgetDeskOrdersBut([6, 7]);
    expect(deskOrderOf(5), "ended").toBeNull();
    expect(deskOrderOf(6)).toEqual([null]);
  });
});

describe("minutesOf", () => {
  it("counts a round's time in whole minutes", () => {
    expect(minutesOf(59_000)).toBe(minutesOf(0));
    expect(minutesOf(6 * 60_000 + 59_000)).toBe(minutesOf(6 * 60_000));
    expect(minutesOf(41 * 60_000)).toContain("41");
    expect(minutesOf(-1000)).toBe(minutesOf(0));
  });
});

describe("silenceOf", () => {
  const at = 100_000_000;
  const min = 60_000;

  it("measures a round under way, the one that may wait for a person included", () => {
    expect(silenceOf("running", at - 6 * min, at, 10)).toEqual({ stage: 1, for: 6 * min });
    expect(silenceOf("asks", at - 21 * min, at, 10)).toEqual({ stage: 2, for: 21 * min });
  });

  it("says no time while the silence is short of the first stage", () => {
    expect(silenceOf("running", at - min, at, 10)).toEqual({ stage: 0, for: null });
  });

  it("does not measure a round that is paused or failed", () => {
    expect(silenceOf("paused", at - 60 * min, at, 10)).toEqual({ stage: 0, for: null });
    expect(silenceOf("failed", at - 60 * min, at, 10)).toEqual({ stage: 0, for: null });
  });
});

describe("a round out of sight", () => {
  const FAILING: Say = {
    ...FAILED,
    run: 71,
    step: "write the tests",
    task: { ref: "AMB-T-7", title: "Fix the search filter", seq: 1 },
    round: { role: 12, startedAt: null },
  };

  /** Where the mark — the seat's chip — stands on the page, and where the seat does; the room shows
   *  from 0 to 100. */
  let at = { top: 150, bottom: 250 };
  let seat = { top: 0, bottom: 0 };
  const scrollBy = vi.fn();
  const box = (top: number, bottom: number) =>
    ({ top, bottom, left: 0, right: 100, width: 100, height: bottom - top, x: 0, y: top, toJSON: () => ({}) }) as DOMRect;

  beforeEach(() => {
    at = { top: 150, bottom: 250 };
    seat = { top: 0, bottom: 0 };
    scrollBy.mockReset();
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      if (this.classList.contains("runroles__room")) return box(0, 100);
      if (this.dataset.attn !== undefined) return box(at.top, at.bottom);
      if (this.classList.contains("runseat")) return box(seat.top, seat.bottom);
      return box(0, 0);
    });
    (HTMLElement.prototype as unknown as { scrollBy: unknown }).scrollBy = scrollBy;
  });

  afterEach(() => {
    vi.restoreAllMocks();
    delete (HTMLElement.prototype as unknown as { scrollBy?: unknown }).scrollBy;
  });

  const notices = () => [...container.querySelectorAll<HTMLButtonElement>(".runroles__unseen")];
  const marks = () => [...container.querySelectorAll<HTMLElement>("[data-attn]")];

  it("says what is below the room at its bottom edge, and scrolls to it only when pressed", async () => {
    roles = [role(12, "Bob")];
    await pane(FAILING);
    expect(seats()[0]!.dataset.attn, "the seat itself was the mark").toBeUndefined();
    expect(marks().map((one) => [one.className, one.dataset.attn])).toEqual([["runseat__chip", "failed"]]);
    const what = tf("auto.run.roles.attn.failed", { n: 1 });
    expect(notices().map((one) => [one.dataset.edge, one.textContent, one.dataset.stop])).toEqual([["bottom", `↓ ${what}`, "true"]]);
    expect(notices()[0]!.getAttribute("aria-label")).toBe(tf("auto.run.roles.unseenDown", { what }));
    expect(scrollBy, "the room scrolled by itself").not.toHaveBeenCalled();

    await act(async () => notices()[0]!.click());
    expect(scrollBy).toHaveBeenCalledWith({ top: 158, behavior: "smooth" });
  });

  it("is read again when the room scrolls, and not before", async () => {
    roles = [role(12, "Bob")];
    await pane({ ...FAILING, run: 72 });
    expect(notices()).toHaveLength(1);

    at = { top: 20, bottom: 90 };
    await pane({ ...FAILING, run: 72, step: "check" });
    expect(notices(), "the notice moved without a scroll").toHaveLength(1);

    const room = container.querySelector<HTMLElement>(".runroles__room")!;
    await act(async () => room.dispatchEvent(new Event("scroll")));
    expect(notices()).toHaveLength(0);

    at = { top: -120, bottom: -20 };
    await act(async () => room.dispatchEvent(new Event("scroll")));
    expect(notices().map((one) => one.dataset.edge)).toEqual(["top"]);
    await act(async () => notices()[0]!.click());
    expect(scrollBy).toHaveBeenCalledWith({ top: -128, behavior: "smooth" });
  });

  it("scrolls to the nearest mark below, though it is written after one further down in the desk before it in the row", async () => {
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockImplementation(function (this: HTMLElement) {
      return this.classList.contains("runroles__room") ? 640 : 0;
    });
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      if (this.classList.contains("runroles__room")) return box(0, 100);
      if (this.dataset.attn !== undefined) {
        return this.closest<HTMLElement>(".runroles__desk")!.dataset.role === "12" ? box(300, 318) : box(150, 168);
      }
      return box(0, 0);
    });
    const failing = (run: number, role: number) => liveRun(run, { role, status: "failed" });
    launched = launchOf([launchRole(12, "Bob", [failing(81, 12)], 1), launchRole(13, "Carol", [failing(82, 13)], 1)]);
    await pane({ ...FAILING, run: 81 }, { launch: 5 });
    expect(marks().map((one) => one.closest<HTMLElement>(".runroles__desk")!.dataset.role), "the desk on the left is written first").toEqual(["12", "13"]);
    expect(notices().map((one) => [one.dataset.edge, one.textContent])).toEqual([["bottom", `↓ ${tf("auto.run.roles.attn.failed", { n: 2 })}`]]);

    await act(async () => notices()[0]!.click());
    expect(scrollBy).toHaveBeenCalledWith({ top: 76, behavior: "smooth" });
  });

  it("counts the marks above and below the room by where they stand, row by row", async () => {
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockImplementation(function (this: HTMLElement) {
      return this.classList.contains("runroles__room") ? 640 : 0;
    });
    // Two to a row: Bob and Carol in the first, scrolled up out of sight but Carol's mark low in its
    // desk, in sight; the third role alone in the second, out of sight below.
    const where: Record<string, DOMRect> = { "12": box(-80, -62), "13": box(40, 58), "14": box(150, 168) };
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      if (this.classList.contains("runroles__room")) return box(0, 100);
      if (this.dataset.attn !== undefined) return where[this.closest<HTMLElement>(".runroles__desk")!.dataset.role!]!;
      return box(0, 0);
    });
    const failing = (run: number, role: number) => liveRun(run, { role, status: "failed" });
    launched = launchOf([
      launchRole(12, "Bob", [failing(81, 12)], 1), launchRole(13, "Carol", [failing(82, 13)], 1), launchRole(14, "山田", [failing(83, 14)], 1),
    ]);
    await pane({ ...FAILING, run: 81 }, { launch: 5 });
    expect(container.querySelector<HTMLElement>(".runroles__desks")!.style.getPropertyValue("--runroles-columns")).toBe("2");
    const what = tf("auto.run.roles.attn.failed", { n: 1 });
    expect(notices().map((one) => [one.dataset.edge, one.getAttribute("aria-label")])).toEqual([
      ["top", tf("auto.run.roles.unseenUp", { what })],
      ["bottom", tf("auto.run.roles.unseenDown", { what })],
    ]);
  });

  it("names nothing for a round that needs no person", async () => {
    roles = [role(12, "Bob")];
    await pane({ ...FAILING, run: 73, state: { ...FAILED.state!, status: "paused", word: "Paused" } });
    expect(marks()).toHaveLength(0);
    expect(notices()).toHaveLength(0);
  });

  it("says a mark is below where the seat is in sight but its mark is cut off at the room's bottom", async () => {
    roles = [role(12, "Bob")];
    seat = { top: 10, bottom: 120 };
    at = { top: 95, bottom: 113 };
    await pane({ ...FAILING, run: 74 });
    expect(notices().map((one) => one.dataset.edge)).toEqual(["bottom"]);

    await act(async () => notices()[0]!.click());
    expect(scrollBy).toHaveBeenCalledWith({ top: 21, behavior: "smooth" });

    at = { top: 74, bottom: 92 };
    const room = container.querySelector<HTMLElement>(".runroles__room")!;
    await act(async () => room.dispatchEvent(new Event("scroll")));
    expect(notices()).toHaveLength(0);
  });
});

describe("attnOf, unseenOf and noticeOf", () => {
  it("marks a round that may wait, one that failed, and one quiet into the second stage", () => {
    expect(attnOf("asks", { stage: 0, for: null })).toBe("asks");
    expect(attnOf("failed", { stage: 0, for: null })).toBe("failed");
    expect(attnOf("running", { stage: 2, for: 1 })).toBe("stalled");
    expect(attnOf("running", { stage: 1, for: 1 })).toBeNull();
    expect(attnOf("paused", { stage: 0, for: null })).toBeNull();
  });

  it("counts a mark as out of sight once any of it is more than 1px past the room's edge", () => {
    const marks = [
      { attn: "asks" as const, top: -2, bottom: 16 },
      { attn: "failed" as const, top: -1, bottom: 17 },
      { attn: "asks" as const, top: 84, bottom: 102 },
      { attn: "stalled" as const, top: 83, bottom: 101 },
    ];
    const { up, down } = unseenOf(0, 100, marks);
    expect(up.map((one) => one.attn)).toEqual(["asks"]);
    expect(down.map((one) => one.attn)).toEqual(["asks"]);
  });

  it("names each kind with how many, in one order, and in the stop colour where one failed or stalled", () => {
    expect(noticeOf([])).toBeNull();
    expect(noticeOf(["asks", "asks"])).toEqual({ what: tf("auto.run.roles.attn.asks", { n: 2 }), stop: false });
    expect(noticeOf(["stalled", "asks", "failed"])).toEqual({
      what: [
        tf("auto.run.roles.attn.asks", { n: 1 }),
        tf("auto.run.roles.attn.failed", { n: 1 }),
        tf("auto.run.roles.attn.stalled", { n: 1 }),
      ].join(" ・ "),
      stop: true,
    });
  });
});

describe("the terminal of a round", () => {
  const RUNNING: Say = {
    ...FAILED,
    run: 61,
    step: "write the tests",
    task: { ref: "AMB-T-7", title: "Fix the search filter", seq: 1 },
    round: { role: 12, startedAt: null },
    state: { ...FAILED.state!, status: "running", word: "Running" },
  };
  const bar = () => container.querySelector<HTMLElement>(".runterm");
  const back = () => container.querySelector<HTMLButtonElement>(".runterm__back")!;
  const notice = () => container.querySelector(".runterm__notice");

  it("turns to the terminal when a seat is pressed, and back to the roles from the bar", async () => {
    roles = [role(12, "Bob")];
    await pane(RUNNING);
    expect(pressed()).toBe("roles");
    const open = seats()[0]!;
    expect(open.getAttribute("aria-label")).toBe(tf("auto.run.seatOpen", { role: "Bob", n: 1, task: "AMB-T-7 Fix the search filter" }));
    await act(async () => open.click());
    expect(pressed()).toBe("terminal");
    expect(shown()).toBeNull();
    expect(bar()?.parentElement?.classList.contains("slot__body"), "the bar is not in the pane's body").toBe(true);
    expect(container.querySelector(".runterm__task")?.textContent).toBe("Bob ・ AMB-T-7 Fix the search filter");
    expect(container.querySelector(".runterm__step")?.textContent).toBe("write the tests");
    expect(notice(), "a turn the reader made was said to be the step's").toBeNull();

    expect(back().textContent).toBe(t("auto.run.backToRoles"));
    await act(async () => back().click());
    expect(pressed()).toBe("roles");
    expect(shown()).not.toBeNull();
    expect(bar(), "the bar left the layout under the roles").not.toBeNull();
  });

  it("says why in one line where a step that may wait for a person turned it", async () => {
    roles = [role(12, "Bob")];
    await pane({ ...RUNNING, run: 62 });
    await pane({ ...RUNNING, run: 62, interactive: true });
    expect(pressed()).toBe("terminal");
    expect(notice()?.textContent).toBe(tf("auto.run.turnedForStep", { role: "Bob" }));
    // A press is the reader's, and the line goes with it.
    await act(async () => back().click());
    await act(async () => toTerminal());
    expect(notice()).toBeNull();
  });

  it("says nothing where the reader had the terminal up already", async () => {
    roles = [role(12, "Bob")];
    await pane({ ...RUNNING, run: 63 });
    await act(async () => toTerminal());
    await pane({ ...RUNNING, run: 63, interactive: true });
    expect(notice()).toBeNull();
  });

  // The way in from the task a failed round was filed as (`../screens/TaskDetailPane`): the pane comes
  // up on the round's terminal, says the step it fell on, and says nothing about a step turning it.
  it("says the step a failed round fell on, where it was opened from the task it was filed as", async () => {
    roles = [role(12, "Bob")];
    showTerminalOf(67);
    await pane({ ...RUNNING, run: 67, step: "upload the release", state: FAILED.state });
    expect(pressed()).toBe("terminal");
    expect(container.querySelector(".runterm__step")?.textContent)
      .toBe(tf("auto.run.stepFailed", { step: "upload the release" }));
    expect(notice(), "the reader opened it, no step turned it").toBeNull();
  });

  it("badges the step with who carries it out, after its name", async () => {
    roles = [role(12, "Bob")];
    showTerminalOf(67);
    await pane({ ...RUNNING, run: 67, step: "wait for CI", stepBy: "script" });
    expect(container.querySelector(".runterm__stepname")?.textContent).toBe("wait for CI");
    expect(container.querySelector(".runterm__step .stepbadge")?.className).toBe("stepbadge stepbadge--script");
    expect(container.querySelector(".runterm__step .stepbadge")?.textContent).toBe(t("auto.step.byScript"));
  });

  it("lists the launch's seats by role, and turns this same pane to the terminal of the one pressed", async () => {
    roles = [role(12, "Bob"), role(13, "Carol", 3, "robot")];
    launched = launchOf([
      launchRole(12, "Bob", [
        liveRun(64, { role: 12, task: { id: 1, ref: "AMB-T-7", title: "Fix the search filter", seq: 1 }, stepName: "write the tests" }),
        liveRun(66, { role: 12, status: "failed", task: { id: 2, ref: "AMB-T-9", title: "Tidy", seq: 1 } }),
      ], 3),
      launchRole(13, "Carol", []),
    ]);
    const went: number[] = [];
    await pane({ ...RUNNING, run: 64 }, { launch: 5, onGoToRun: (run) => went.push(run) });
    expect(pressed()).toBe("roles");
    expect(desks().map((one) => one.dataset.role), "a role with no task has a desk").toEqual(["12"]);
    expect(idle().map((one) => one.dataset.role)).toEqual(["13"]);
    expect(seats().map((one) => [one.dataset.run, one.dataset.state, one.getAttribute("aria-current")])).toEqual([
      ["64", "running", "true"],
      ["66", "failed", null],
    ]);
    expect(seats().map((one) => one.getAttribute("aria-label"))).toEqual([
      tf("auto.run.seatOpen", { role: "Bob", n: 1, task: "AMB-T-7 Fix the search filter" }),
      tf("auto.run.seatOpen", { role: "Bob", n: 2, task: "AMB-T-9 Tidy" }),
    ]);
    // The seat nobody is in has no row: the squares say it.
    expect(desks()[0]!.querySelectorAll(".runroles__seats > li")).toHaveLength(2);

    // The seat in front turns this pane to its own terminal.
    await act(async () => seats()[0]!.click());
    expect(pressed()).toBe("terminal");
    expect(went).toEqual([]);

    // Another seat is reached from the roles alone: the bar names no other seat.
    expect(container.querySelector(".runterm__strip"), "the bar lists the other seats").toBeNull();
    await act(async () => back().click());
    await act(async () => seats()[1]!.click());
    expect(went).toEqual([66]);
    // Put in front in the same place, it comes up on its terminal.
    await pane({ ...RUNNING, run: 66, state: FAILED.state }, { launch: 5, onGoToRun: (run) => went.push(run) });
    expect(pressed()).toBe("terminal");
  });

  it("says the seat and how long its round has run on the bar over its terminal", async () => {
    roles = [role(12, "Bob")];
    launched = launchOf([launchRole(12, "Bob", [liveRun(63, { role: 12 }), liveRun(64, { role: 12 })])]);
    await pane({ ...RUNNING, run: 64, round: { role: 12, startedAt: Date.now() - 65_000 } }, { launch: 5 });
    await act(async () => seats().find((one) => one.dataset.run === "64")!.click());
    expect(pressed()).toBe("terminal");
    expect(container.querySelector(".runterm__task")?.textContent)
      .toBe(`Bob ・ ${tf("auto.run.seat", { n: 2 })} ・ AMB-T-7 Fix the search filter`);
    const time = container.querySelector(".runterm__time")?.textContent;
    expect([tf("face.elapsed", { time: "1:05" }), tf("face.elapsed", { time: "1:06" })]).toContain(time);
    expect(container.querySelector(".runterm__time .runroles__pulse"), "a round under way has no dot").not.toBeNull();

    // A step that may wait for a person is not drawn as one at work.
    await pane({ ...RUNNING, run: 64, interactive: true, round: { role: 12, startedAt: Date.now() - 65_000 } }, { launch: 5 });
    expect(container.querySelector(".runterm__time")).not.toBeNull();
    expect(container.querySelector(".runterm__time .runroles__pulse")).toBeNull();

    // A paused round has stopped at a moment the pane does not know.
    await pane({ ...RUNNING, run: 64, state: { ...FAILED.state!, status: "paused", word: "Paused" } }, { launch: 5 });
    expect(container.querySelector(".runterm__time")).toBeNull();
  });

  it("draws a run kept from before launches as one desk, the run its one seat", async () => {
    roles = [role(12, "Bob")];
    await pane({ ...RUNNING, run: 69 });
    expect(desks().map((one) => one.dataset.role)).toEqual(["12"]);
    expect(seats().map((one) => one.dataset.run)).toEqual(["69"]);
  });
});

describe("the seats of a launch", () => {
  const FRONT: Say = { ...FAILED, run: 5, interactive: true, state: { ...FAILED.state!, status: "running", word: "Running" } };

  it("numbers a run by its place among its role's seats", () => {
    const launch = launchOf([launchRole(1, "A", [liveRun(4)]), launchRole(2, "B", [liveRun(7), liveRun(5)])]);
    expect(seatOf(launch, 5)).toEqual({ role: "B", n: 2 });
    expect(seatOf(launch, 9)).toBeNull();
    expect(seatOf(null, 5)).toBeNull();
  });

  it("says how a seat stands, and that it may wait for a person off its own step or the pane's own run", () => {
    expect(seatStateOf(liveRun(5), FRONT)).toBe("asks");
    expect(seatStateOf(liveRun(6), FRONT)).toBe("running");
    expect(seatStateOf(liveRun(6, { interactive: true }), FRONT)).toBe("asks");
    expect(seatStateOf(liveRun(6, { waitsForRoom: true }), FRONT)).toBe("waiting");
    expect(seatStateOf(liveRun(6, { status: "paused" }), FRONT)).toBe("paused");
    expect(seatStateOf(liveRun(6, { status: "failed" }), FRONT)).toBe("failed");
  });
});

describe("the silence of each seat", () => {
  const min = 60_000;
  const FRONT: Say = { ...FAILED, run: 81, state: { ...FAILED.state!, status: "running", word: "Running" } };
  const seat = (run: number) => container.querySelector<HTMLElement>(`.runseat[data-run="${run}"]`)!;

  it("marks a seat out of sight by when its own terminal last printed, its desk and square with it", async () => {
    roles = [role(12, "Bob"), role(14, "Carol")];
    launched = launchOf([
      launchRole(12, "Bob", [liveRun(81, { role: 12 })]),
      launchRole(14, "Carol", [liveRun(82, { role: 14 }), liveRun(83, { role: 14 })]),
    ]);
    outputs = new Map([[82, Date.now() - 12 * min - 10_000], [83, Date.now() - 30_000]]);
    await pane(FRONT, { launch: 5 });
    expect(hearing, "the terminals out of sight are not read while seats out of sight are at work").toBe(true);
    expect(seat(82).dataset.quiet).toBe("1");
    expect(seat(82).querySelector(".runseat__chip")?.textContent)
      .toBe(tf("auto.run.roles.quiet", { time: minutesOf(12 * min) }));
    expect(seat(82).querySelector(".runseat__time"), "a quiet seat says its time as well").toBeNull();
    expect(seat(83).dataset.quiet, "a seat that printed a moment ago is marked").toBeUndefined();
    const [bob, carol] = desks();
    expect(carol!.dataset.state).toBe("stall");
    expect(bob!.dataset.state, "the desk of a seat that is not quiet is marked").toBeUndefined();
    expect([...carol!.querySelectorAll<HTMLElement>(".runroles__squares > i")].map((one) => one.dataset.state))
      .toEqual(["stall", "on"]);
  });

  it("measures the second stage against each seat's own step", async () => {
    roles = [role(14, "Carol")];
    launched = launchOf([launchRole(14, "Carol", [liveRun(81, { role: 14 }), liveRun(82, { role: 14 }), liveRun(83, { role: 14 })])]);
    outputs = new Map([[82, Date.now() - 25 * min], [83, Date.now() - 25 * min]]);
    await pane(FRONT, { launch: 5, expected: new Map([["run-82", 10], ["run-83", 30]]) });
    expect(seat(82).dataset.quiet, "past twice its 10 minutes").toBe("2");
    expect(seat(83).dataset.quiet, "short of twice its 30 minutes").toBe("1");
  });

  it("reads nothing while no seat out of sight is at work", async () => {
    roles = [role(12, "Bob")];
    launched = launchOf([launchRole(12, "Bob", [liveRun(81, { role: 12 }), liveRun(82, { role: 12, status: "paused" })])]);
    outputs = new Map([[82, Date.now() - 60 * min]]);
    await pane(FRONT, { launch: 5 });
    expect(hearing).toBe(false);
    expect(seat(82).dataset.quiet, "a paused round is measured").toBeUndefined();
  });
});
