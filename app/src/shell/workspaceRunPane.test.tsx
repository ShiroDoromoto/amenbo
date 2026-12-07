// @vitest-environment jsdom
// The pane an automation run is drawn in, and the terminal in it being swapped at every step.
//
// **One run is one pane.** A run is a line of steps and each step is a terminal of its own, so a pane
// per step would have the page rearrange itself under a reader at every report — the one thing the
// arrangement promises does not happen (`AMB-D-939`). The place stands still and what is running in
// it is what changes, which is invisible in code that looks right either way: a second pane is a
// working screen too, until somebody is reading the first one.
//
// **And it stands quietly.** A run opens its pane by itself, and may be a run in a project the reader
// is not looking at, so neither the pane being worked in nor the page moves. What says a pane has
// arrived is the ring, which is up for a moment and gone.
//
// **The pane takes up the terminal the host started.** A step's terminal is started, and the one
// before it ended, on the host whether or not the pane is drawn (`crate::pty::open_step`), so what the
// face does with a step is put its session on the run's place for the pane to draw.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PaneStart } from "../talk/terminal";
import type { BuiltinRun, StepOpened, StepRun } from "../talk/automationStep";
import type { AutomationLaunchStateDto, AutomationRunCardDto } from "../bindings/bindings";
import { faceOf, showTerminalOf } from "./runFaces";

const hoisted = vi.hoisted(() => ({
  /** Every opening the face asked for, in order. */
  opened: [] as PaneStart[],
  /** The sessions the face asked to be ended, in order. */
  ended: [] as string[],
  /** Whoever the face handed to `onStep`, so a test can put a step through it. */
  heard: null as ((one: StepOpened) => void) | null,
  /** The runs the pane asked to be force-cancelled, in order. */
  stopped: [] as number[],
  /** The paused runs the pane asked to be cancelled, in order. */
  canceled: [] as number[],
  /** The runs the pane asked to be paused, in order. */
  paused: [] as number[],
  /** The runs the pane asked to be paused before their next task, in order. */
  pausedBeforeTask: [] as number[],
  /** The runs the pane asked to be picked up again, in order. */
  resumed: [] as number[],
  /** The failed runs the pane said were seen, in order. */
  acknowledged: [] as number[],
  /** What the question above a removal is answered with. */
  says: true,
  /** The steps the host says are running as the face comes up (`standingSteps`). */
  standing: [] as StepOpened[],
  /** The runs the host answers the face's panes with (`useRunCards`). */
  cards: [] as AutomationRunCardDto[],
  /** The runs the host answers a read made at once with (`fetchRunCards`). */
  fetched: [] as AutomationRunCardDto[],
  /** What the host answers a launch's pane with (`useLaunchState`). */
  launch: null as AutomationLaunchStateDto | null,
  /** The launches the header was pressed on, as `pause 3`, `resume 3` or `stop 3`, in order — and its
   *  menu's writes, as `limit 3 4` or `priority 3 true 2,1`. */
  launchMoves: [] as string[],
}));

vi.mock("../talk/agent", () => ({
  mountAgentFrame: (
    _host: HTMLElement,
    _lang: string,
    on: { opened: (s: string) => void },
    start: PaneStart = {},
  ) => {
    hoisted.opened.push(start);
    on.opened(start.session ?? `s${hoisted.opened.length}`);
    return Promise.resolve(() => {});
  },
}));

vi.mock("../talk/automationStep", () => ({
  onStep: (fn: (one: StepOpened) => void) => {
    hoisted.heard = fn;
    return () => { hoisted.heard = null; };
  },
  standingSteps: () => Promise.resolve(hoisted.standing),
}));

vi.mock("../talk/terminal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../talk/terminal")>()),
  endTerminal: (session: string) => {
    hoisted.ended.push(session);
    return Promise.resolve();
  },
}));

vi.mock("../talk/frames", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../talk/frames")>()),
  frameNames: async () => new Map(),
  nameFrame: async () => new Map(),
  savedLayout: async () => null,
  keepLayout: async () => {},
}));

vi.mock("../core/automations", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../core/automations")>()),
  useRunCards: () => hoisted.cards,
  fetchRunCards: (runs: readonly number[]) => Promise.resolve(hoisted.fetched.filter((one) => runs.includes(one.run))),
  useLaunchState: (launch: number | null) => (launch === null ? null : hoisted.launch),
  pauseLaunchBeforeNextTask: (launch: number) => {
    hoisted.launchMoves.push(`pause ${launch}`);
    return Promise.resolve();
  },
  resumeLaunch: (launch: number) => {
    hoisted.launchMoves.push(`resume ${launch}`);
    return Promise.resolve();
  },
  stopLaunch: (launch: number) => {
    hoisted.launchMoves.push(`stop ${launch}`);
    return Promise.resolve();
  },
  setLaunchLimit: (launch: number, limit: number | null) => {
    hoisted.launchMoves.push(`limit ${launch} ${limit}`);
    return Promise.resolve();
  },
  resetLaunchLimit: (launch: number) => {
    hoisted.launchMoves.push(`limit back ${launch}`);
    return Promise.resolve();
  },
  setLaunchPriority: (launch: number, on: boolean, roleIds: readonly number[]) => {
    hoisted.launchMoves.push(`priority ${launch} ${on} ${roleIds.join()}`);
    return Promise.resolve();
  },
  forceCancelRun: (run: number) => {
    hoisted.stopped.push(run);
    return Promise.resolve(true);
  },
  cancelRun: (run: number) => {
    hoisted.canceled.push(run);
    return Promise.resolve();
  },
  pauseRun: (run: number) => {
    hoisted.paused.push(run);
    return Promise.resolve();
  },
  pauseBeforeNextTask: (run: number) => {
    hoisted.pausedBeforeTask.push(run);
    return Promise.resolve();
  },
  resumeRun: (run: number) => {
    hoisted.resumed.push(run);
    return Promise.resolve();
  },
  acknowledgeRun: (run: number) => {
    hoisted.acknowledged.push(run);
    return Promise.resolve();
  },
}));

vi.mock("../core/dialog", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../core/dialog")>()),
  confirmDialog: () => Promise.resolve(hoisted.says),
}));

vi.mock("../files/FilesPanel", () => ({ FilesPanel: () => null }));
vi.mock("../files/FolderTree", () => ({ FolderTree: () => null }));
vi.mock("../mock/adapter", () => ({
  dataAdapter: { listProjects: () => [{ id: 1, name: "amenbo" }] },
}));
vi.mock("../core/boundFolders", () => ({
  useBoundFolders: () => ({
    all: [{ path: "/work/a", exists: true }],
    live: [{ path: "/work/a", exists: true }],
    answered: true,
  }),
}));

import { WorkspaceFace } from "./WorkspaceFace";
import { exactLabel, statusLabel, t, tf } from "../core/i18n";
import { builtinWord } from "../core/builtinWords";
import { RefNavProvider, type RefNav } from "../core/refNav";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

const q = (sel: string) => [...container.querySelectorAll<HTMLElement>(sel)];
/** The places drawn on the page that is up. */
const panes = () => q(".slot:not(.slot--empty)");
/** Which place the face says is being worked in, or null where it says none. */
const worked = () => container.querySelector(".slot--focused")?.getAttribute("data-hand") ?? null;

/** Press the one control that takes a place away, on the pane that is up. */
async function close() {
  await act(async () => {
    q(".slot__end")[0]!.click();
    await new Promise((r) => setTimeout(r, 0));
  });
}

function step(over: Partial<StepRun> = {}): StepRun {
  return {
    runStep: 1,
    automation: 3,
    placement: 11,
    automationName: "家計簿の開発ループ",
    name: "取る",
    task: { id: 5252, ref: "AMB-T-5252", title: "ペインのヘッダを描く", seq: 1 },
    session: "step-1",
    agent: "claude",
    folder: "/work/a",
    interactive: false,
    expectedMinutes: 10,
    ...over,
  };
}

/** Run 7, as the host reads it for the pane. */
function runCard(over: Partial<AutomationRunCardDto> = {}): AutomationRunCardDto {
  return {
    run: 7,
    project: 1,
    projectName: "amenbo",
    automation: 3,
    automationName: "家計簿の開発ループ",
    status: "running",
    pauseRequested: false,
    pauseBeforeNextTask: false,
    pausableBeforeNextTask: false,
    waiting: false,
    waitsForRoom: false,
    stepName: "取る",
    stepsDone: 1,
    passes: [],
    reportWithheld: [],
    acknowledged: false,
    ...over,
  };
}

function builtin(over: Partial<BuiltinRun> = {}): BuiltinRun {
  return {
    automation: 3,
    placement: 12,
    automationName: "家計簿の開発ループ",
    name: "worktree を切る",
    key: "worktree_cut",
    task: { id: 5252, ref: "AMB-T-5252", title: "ペインのヘッダを描く", seq: 1 },
    finished: false,
    waiting: false,
    ...over,
  };
}

/** Put a step of run 7 through the road the host tells the window on. */
async function arrive(one: Partial<StepOpened> = {}) {
  await act(async () => {
    hoisted.heard?.({ run: 7, project: 1, step: step(), missing: [], ...one });
    await new Promise((r) => setTimeout(r, 0));
  });
}

async function mount() {
  await act(async () => {
    root.render(createElement(WorkspaceFace, { onWindow: () => {}, note: null, projectId: 1 }));
    await new Promise((r) => setTimeout(r, 0));
  });
}

beforeEach(() => {
  localStorage.clear();
  window.innerWidth = 1600;
  hoisted.opened = [];
  hoisted.ended = [];
  hoisted.heard = null;
  hoisted.stopped = [];
  hoisted.canceled = [];
  hoisted.paused = [];
  hoisted.pausedBeforeTask = [];
  hoisted.resumed = [];
  hoisted.acknowledged = [];
  hoisted.says = true;
  hoisted.standing = [];
  hoisted.cards = [];
  hoisted.fetched = [];
  hoisted.launch = null;
  hoisted.launchMoves = [];
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("the pane a run is drawn in", () => {
  it("stands on the first step and takes up the terminal the host started for it", async () => {
    await mount();
    expect(panes()).toHaveLength(0);

    await arrive();
    expect(panes()).toHaveLength(1);
    const start = hoisted.opened[hoisted.opened.length - 1]!;
    expect(start.session).toBe("step-1");
    expect(start.runStep).toBe(1);
    // What a person opens in the place after the step is a session of its own, with nothing of it
    // written on the frame: the place is the run's (`AMB-D-869`).
    expect(start.fresh).toBe(true);
    expect(start.agent).toBe("claude");
    expect(start.cwd).toBe("/work/a");
  });

  it("stands for a step told before the face was up", async () => {
    // A run started from the command line before the workspace was ever asked for has its step's
    // terminal running with nobody told (`crate::automation`'s `StepsStanding`).
    hoisted.standing = [{ run: 7, project: 1, step: step(), missing: [] }];
    await mount();

    expect(panes()).toHaveLength(1);
    expect(hoisted.opened[hoisted.opened.length - 1]!.session).toBe("step-1");
  });

  it("does not take the pane being worked in", async () => {
    await mount();
    await arrive();
    expect(worked()).toBe(null);
  });

  it("keeps one pane at the next step, and draws the next step's terminal in it", async () => {
    await mount();
    await arrive();

    await arrive({ step: step({ runStep: 2, name: "直す", session: "step-2" }) });
    expect(panes()).toHaveLength(1);
    // The host ended the terminal before it, so the face ends nothing itself.
    expect(hoisted.ended).toEqual([]);
    // The second pane is handed the second step's session, not the first one's: told to take up the
    // session before it, it would draw the step that is over.
    expect(hoisted.opened[hoisted.opened.length - 1]!.session).toBe("step-2");
  });

  it("touches nothing where the run was stopped instead", async () => {
    await mount();
    await arrive();
    const openings = hoisted.opened.length;

    await arrive({ step: undefined, missing: ["下書き"] });
    expect(panes()).toHaveLength(1);
    expect(hoisted.opened).toHaveLength(openings);
    // The terminal of the step before it is the whole of what a reader has to go on, so nothing here
    // ends it: that belongs to whatever stopped the run.
    expect(hoisted.ended).toEqual([]);
  });
});

describe("what the row above a run's pane says, and what closing it does", () => {
  it("says where the run has got to, and marks the pane as a run's", async () => {
    // The four are the ledger's and the execution row's, never the agent's word about itself
    // (`AMB-D-858`, `../talk/nameplate`).
    await mount();
    await arrive();

    expect(q(".plate__step b")[0]?.textContent).toBe("取る");
    expect(q(".plate__no")[0]?.textContent).toBe("#7");
    expect(q(".plate-run__task")[0]?.textContent).toBe("AMB-T-5252");
    expect(q(".plate-run__title")[0]?.textContent).toBe("ペインのヘッダを描く");
    expect(q(".plate__auto")[0]?.hidden).toBe(false);
    // Headed with the automation the run is running, not with the folder the place stands in.
    expect(q(".plate__name")[0]?.textContent).toBe("家計簿の開発ループ");
    // Drawn as a run's pane, in the run's colour (`AMB-T-5428`).
    expect(q(".slot--run")).toHaveLength(1);
  });

  it("says the task a step took after it opened, on the same terminal", async () => {
    // A step that takes its task opens with none, and the host tells the window again once it has
    // taken one (`crate::automation::retell_task`, `AMB-T-5427`). The step and its terminal are the
    // same ones, so the pane is not built again: only the row moves.
    await mount();
    await arrive({ step: step({ task: undefined }) });
    expect(q(".plate-run__task")[0]?.textContent ?? "").toBe("");
    const openings = hoisted.opened.length;

    await arrive();

    expect(q(".plate-run__task")[0]?.textContent).toBe("AMB-T-5252");
    expect(q(".plate-run__title")[0]?.textContent).toBe("ペインのヘッダを描く");
    expect(panes()).toHaveLength(1);
    expect(hoisted.opened).toHaveLength(openings);
    expect(hoisted.ended).toEqual([]);
  });

  it("says a run waiting for room before an action that takes one run at a time is waiting for room", async () => {
    // The run is still running, so the mark glows, and the chip says what it is doing (`AMB-D-1010`).
    // It is still on its task, which the row goes on naming.
    hoisted.cards = [runCard({ waitsForRoom: true })];
    await mount();
    await arrive();

    expect(q(".plate__state")[0]?.hidden).toBe(false);
    expect(q(".plate__state")[0]?.textContent).toBe(t("auto.run.roomWait"));
    expect(q(".plate__auto")[0]?.dataset.run).toBe("on");
    expect(q(".plate-run__task")[0]?.textContent).toBe("AMB-T-5252");
  });

  it("says nothing of the run's state before the run has been read", async () => {
    await mount();
    await arrive();

    expect(q(".plate__state")[0]?.hidden).toBe(true);
    expect(q(".slot__band")).toHaveLength(0);
  });

  it("says the run is running, and that it has completed once it has, on the same pane", async () => {
    // A run's pane outlives its last step: a completed run's pane went on naming the step it ended
    // on, and a reader took it for a run stopped partway (`AMB-T-5506`).
    hoisted.cards = [runCard()];
    await mount();
    await arrive();
    // Running has no chip: the mark in front of the name glows instead (`AMB-D-1010`).
    expect(q(".plate__state")[0]?.hidden).toBe(true);
    expect(q(".plate__auto")[0]?.dataset.run).toBe("on");
    const openings = hoisted.opened.length;

    hoisted.cards = [runCard({ status: "completed", exitName: "" })];
    await arrive();

    expect(q(".plate__state")[0]?.hidden).toBe(false);
    expect(q(".plate__state")[0]?.textContent).toBe(t("auto.run.completed"));
    expect(q(".plate__state")[0]?.dataset.state).toBe("completed");
    expect(q(".plate__auto")[0]?.dataset.run).toBe("still");
    expect(q(".slot__band")).toHaveLength(0);
    // Only the row moved: the step and its terminal are the same ones.
    expect(hoisted.opened).toHaveLength(openings);
  });

  it("says a failure at a way out by that way out, and takes the reader's word that it was seen", async () => {
    // The row already says which step, so the band says only why — here the way out that called for
    // a person, drawn as the picture draws it — and holds the press that answers it (`AMB-T-5529`).
    hoisted.cards = [runCard({
      status: "failed",
      stoppedReason: "halted",
      actionName: "下ごしらえ",
      exitName: "*",
    })];
    await mount();
    await arrive();

    expect(q(".plate__state")[0]?.textContent).toBe(t("auto.run.failed"));
    expect(q(".slot__band")).toHaveLength(1);
    expect(q(".slot__exit")[0]?.textContent).toBe(t("auto.pic.errorExit"));
    expect(q(".slot__exit--error")).toHaveLength(1);
    expect(q(".slot__band-why")[0]?.textContent)
      .toBe(tf("face.runStoppedAt", { exit: t("auto.pic.errorExit") }));

    await act(async () => {
      q(".slot__bandact")[0]!.click();
      await new Promise((r) => setTimeout(r, 0));
    });
    expect(hoisted.acknowledged).toEqual([7]);

    // Once seen, the band stays to say why, with nothing left to press — and says who saw it, a
    // person or their AI (`AMB-D-989`).
    hoisted.cards = [runCard({
      status: "failed", stoppedReason: "halted", exitName: "*", acknowledged: true, acknowledgedBy: "human",
    })];
    await arrive();
    expect(q(".slot__band")).toHaveLength(1);
    expect(q(".slot__bandact")).toHaveLength(0);
    expect(q(".slot__band-seen")[0]?.textContent).toContain(t("auto.run.seenBy"));
    expect(q(".slot__band-seen")[0]?.textContent).toContain(t("facet.human"));
  });

  it("goes to the picture from a failed run's band, and to the history once any run is over (AMB-T-5539)", async () => {
    const went: unknown[][] = [];
    const nav: RefNav = {
      openAutomation: (...args) => went.push(["picture", ...args]),
      openRuns: (...args) => went.push(["runs", ...args]),
    };
    hoisted.cards = [runCard({ status: "failed", stoppedReason: "halted", exitName: "*" })];
    await act(async () => {
      root.render(
        createElement(RefNavProvider, {
          value: nav,
          children: createElement(WorkspaceFace, { onWindow: () => {}, note: null, projectId: 1 }),
        }),
      );
      await new Promise((r) => setTimeout(r, 0));
    });
    await arrive();

    // The band's quiet press opens the picture with the box the step was opened from pressed.
    const picture = [...q(".slot__bandact")].find((one) => one.textContent === t("auto.run.seePicture"))!;
    await act(async () => picture.click());
    expect(went).toEqual([["picture", 1, 3, 11]]);

    // The row says where the run is read from now. A failure nobody has acknowledged is still on the
    // "running" tab (`AMB-D-955`), so that is where it sends the reader (`AMB-T-5672`).
    const running = q(".slot__runlink")[0]!;
    expect(running.textContent).toBe(t("auto.run.seeRunning"));
    await act(async () => running.click());
    expect(went[1]).toEqual(["runs", 1, "running"]);

    // Once acknowledged, the run has moved to the history tab, and the press follows it there.
    hoisted.cards = [runCard({ status: "failed", stoppedReason: "halted", exitName: "*", acknowledged: true })];
    await arrive();
    const history = q(".slot__runlink")[0]!;
    expect(history.textContent).toBe(t("auto.run.seeHistory"));
    // A narrow pane draws only its mark, so the word is kept where a pointer finds it.
    expect(history.title).toBe(t("auto.run.seeHistory"));
    await act(async () => history.click());
    expect(went[2]).toEqual(["runs", 1, "history"]);
  });

  it("offers neither while the run is going, nor where there is no ledger to go to", async () => {
    await mount();
    await arrive();
    expect(q(".slot__runlink")).toHaveLength(0);

    hoisted.cards = [runCard({ status: "failed", stoppedReason: "crashed" })];
    await arrive();
    expect([...q(".slot__bandact")].map((one) => one.textContent)).not.toContain(t("auto.run.seePicture"));
    expect(q(".slot__runlink")).toHaveLength(0);
  });

  it("says any other failure by its reason", async () => {
    // A program that exited before it reported left by no way out (`crashed`).
    hoisted.cards = [runCard({ status: "failed", stoppedReason: "crashed" })];
    await mount();
    await arrive();

    expect(q(".slot__band-why")[0]?.textContent).toBe(t("auto.run.crashed"));
    expect(q(".slot__exit")).toHaveLength(0);
  });

  /** The pane's run mark, and the moves its list holds once it is opened — drawn on the page's body. */
  const mark = () => q(".slot__runacts .runacts__mark");
  async function moves(): Promise<HTMLButtonElement[]> {
    await act(async () => { mark()[0]!.click(); });
    return [...document.body.querySelectorAll<HTMLButtonElement>(".runacts__one")];
  }
  async function pick(one: HTMLButtonElement) {
    await act(async () => {
      one.click();
      await new Promise((r) => setTimeout(r, 0));
    });
  }

  it("pauses and force-cancels a going run from its pane, named in the running tab's words", async () => {
    // A reader watching a run is in its pane, and had to go to the running tab to act on it
    // (`AMB-T-5507`). The moves are behind one mark (`./RunActs`): a run going is paused at the end
    // of the action or of the task, or force-cancelled (`AMB-D-1002`, `AMB-D-1019`), and
    // force-cancelling keeps the pane.
    hoisted.cards = [runCard({ pausableBeforeNextTask: true })];
    await mount();
    await arrive();
    expect(mark()[0]?.querySelector('[data-icon="pause"]')).not.toBeNull();
    expect((await moves()).map((b) => b.textContent)).toEqual([
      t("auto.run.pauseAfterAction"),
      t("auto.run.pauseAfterTask"),
      t("auto.run.forceCancel"),
    ]);
    // Opening the list moves nothing.
    expect(hoisted.paused).toEqual([]);

    await pick((await moves())[0]!);
    expect(hoisted.paused).toEqual([7]);

    await pick((await moves())[1]!);
    expect(hoisted.pausedBeforeTask).toEqual([7]);

    await pick((await moves())[2]!);
    expect(hoisted.stopped).toEqual([7]);
    expect(panes()).toHaveLength(1);
  });

  it("will not ask for a pause twice while one is on its way", async () => {
    hoisted.cards = [runCard({ pauseRequested: true })];
    await mount();
    await arrive();

    const [action, task, stop] = await moves();
    expect(action!.disabled).toBe(true);
    expect(task!.disabled).toBe(true);
    expect(stop!.disabled).toBe(false);
  });

  // Asked to pause before its next task, the pane says the run is waiting to pause, and the pause at
  // the end of the action under way can still be pressed (`AMB-D-1019`).
  it("says a run asked to pause before its next task is waiting to pause, and keeps its pause", async () => {
    hoisted.cards = [runCard({ pauseBeforeNextTask: true })];
    await mount();
    await arrive();

    expect(container.textContent).toContain(t("auto.run.pausing"));
    const [action, task] = await moves();
    expect(action!.disabled).toBe(false);
    expect(task!.disabled).toBe(true);
    expect(task!.textContent).toBe(t("auto.run.pauseAfterTaskWaiting"));
  });

  it("picks a held run up again, or cancels it, from its pane", async () => {
    // A paused run has nothing under way, so it is cancelled rather than force-cancelled
    // (`AMB-D-1002`).
    hoisted.cards = [runCard({ status: "paused" })];
    await mount();
    await arrive();
    expect(mark()[0]?.querySelector('[data-icon="play"]')).not.toBeNull();
    expect((await moves()).map((b) => b.textContent)).toEqual([t("auto.run.resume"), t("auto.run.cancel")]);

    await pick((await moves())[0]!);
    expect(hoisted.resumed).toEqual([7]);

    await pick((await moves())[1]!);
    expect(hoisted.canceled).toEqual([7]);
    expect(hoisted.stopped).toEqual([]);
  });

  it("offers no moves on a run that is over, or not read yet", async () => {
    await mount();
    await arrive();
    expect(mark()).toHaveLength(0);

    hoisted.cards = [runCard({ status: "completed", exitName: "" })];
    await arrive();
    expect(mark()).toHaveLength(0);
  });

  it("cannot be taken away while its run is going", async () => {
    // A run left going with its pane gone is one nobody can see, reach or stop — and a pane press
    // that stopped a run on the way out was one made meaning only to tidy the page (`AMB-T-5529`).
    hoisted.cards = [runCard()];
    await mount();
    await arrive();

    expect((q(".slot__end")[0] as HTMLButtonElement).disabled).toBe(true);
    await close();

    expect(hoisted.stopped).toEqual([]);
    expect(panes()).toHaveLength(1);
  });

  it("is taken away once its run is over, and stops nothing on the way", async () => {
    hoisted.cards = [runCard({ status: "completed", exitName: "" })];
    await mount();
    await arrive();

    expect((q(".slot__end")[0] as HTMLButtonElement).disabled).toBe(false);
    await close();

    expect(hoisted.stopped).toEqual([]);
    expect(panes()).toHaveLength(0);
    expect(hoisted.ended).toEqual(["step-1"]);
  });

  it("asks nothing once its run is over, there being no conversation to lose", async () => {
    // Every step opens a conversation of its own, so a run's place holds no way back to lose.
    hoisted.cards = [runCard({ status: "completed", exitName: "" })];
    await mount();
    await arrive();
    hoisted.says = false;

    await close();

    expect(panes()).toHaveLength(0);
  });

  it("stops nothing when an ordinary pane is closed", async () => {
    // The way out of an ordinary pane is what it always was. Only a pane standing for a run has a
    // run to stop, and a face that asked anyway would be stopping runs nobody started.
    await mount();
    await act(async () => {
      container.querySelector<HTMLElement>(".slot--empty .slot__open")!
        .dispatchEvent(new MouseEvent("click", { bubbles: true }));
      await new Promise((r) => setTimeout(r, 0));
    });
    expect(panes(), "the pane a person opened is up").toHaveLength(1);

    await close();

    expect(hoisted.stopped).toEqual([]);
    expect(panes()).toHaveLength(0);
  });
});

describe("a built-in on a run's pane", () => {
  /** The card a built-in stands on, where one is drawn. */
  const card = () => q(".slot__builtin");

  it("stands the pane on the card when the run starts with one, and opens no terminal", async () => {
    // A run that starts with a built-in has no terminal to stand its pane on, and the pane is stood
    // at once all the same (`AMB-D-964`).
    await mount();
    await arrive({ step: undefined, builtin: builtin({ task: undefined }) });

    expect(panes()).toHaveLength(1);
    expect(card()).toHaveLength(1);
    expect(hoisted.opened).toHaveLength(0);
    // The row above says the run and the built-in, as it says a step, and marks it as a built-in. The
    // card does not say its name again.
    expect(q(".plate__step b")[0]?.textContent).toBe("worktree を切る");
    expect(q(".plate__builtin")[0]?.hidden).toBe(false);
    expect(card()[0]?.textContent).not.toContain("worktree を切る");
    expect(q(".slot--run")).toHaveLength(1);
  });

  it("takes the place of the step before it, and writes itself over when it is done", async () => {
    await mount();
    await arrive();
    await arrive({ step: undefined, builtin: builtin() });

    expect(panes()).toHaveLength(1);
    expect(card()).toHaveLength(1);
    expect(q(".workspace__face")).toHaveLength(0);
    // The task is the row's to say, on its second line.
    expect(q(".plate-run__task")[0]?.textContent).toBe("AMB-T-5252");
    expect(q(".slot__builtin-spin")).toHaveLength(1);
    expect(q(".slot__builtin-done")).toHaveLength(0);

    await arrive({ step: undefined, builtin: builtin({ finished: true }) });

    // One card, said again — not a second one stacked under it — with the tick in place of the turn.
    expect(card()).toHaveLength(1);
    expect(q(".slot__builtin-spin")).toHaveLength(0);
    expect(q(".slot__builtin-done")[0]?.getAttribute("aria-label")).toBe(t("auto.run.completed"));
  });

  it("says which way out a built-in left by once it has been carried out", async () => {
    await mount();
    await arrive({ step: undefined, builtin: builtin() });
    expect(card()[0]!.querySelectorAll(".actport")).toHaveLength(0);

    await arrive({ step: undefined, builtin: builtin({ finished: true, exitName: "*" }) });

    // The mark the picture draws the error way out with, and no sentence around it.
    const mark = card()[0]!.querySelector(".actport--error");
    expect(mark?.textContent).toBe(t("auto.pic.errorExit"));
  });

  it("says it is waiting and what for, and names no task, while a built-in waits for one", async () => {
    await mount();
    await arrive({
      step: undefined,
      builtin: builtin({
        name: "タスクに着手する",
        key: "take_task",
        task: undefined,
        waiting: true,
        looksFor: "assignee:me-ai status:todo ready:yes",
      }),
    });

    expect(card()).toHaveLength(1);
    expect(q(".slot__builtin-spin")[0]?.getAttribute("aria-label")).toBe(t("auto.run.taskWait"));
    // What it looks for, as the chips the placement's panel answers it with rather than the expression.
    const chips = [...card()[0]!.querySelectorAll(".filterchips .chip")].map((one) => one.textContent);
    expect(chips).toEqual([
      t("filter.opt.assignee.meAi"),
      statusLabel("todo"),
      t("auto.step.readyYes"),
    ]);
    // And no task: the one it closed before is not the one it is on. The line stays, empty, so the
    // header keeps its three lines (`AMB-T-5739`).
    expect(q(".plate-run")[0]?.textContent).toBe("");
  });

  it("says in words that it waits, and that it goes on by itself or stops by the row (AMB-T-5753)", async () => {
    await mount();
    await arrive({
      step: undefined,
      builtin: builtin({ name: "タスクに着手する", key: "take_task", task: undefined, waiting: true, looksFor: "status:todo" }),
    });

    expect(q(".slot__builtin-word")[0]?.textContent).toBe(t("auto.run.body.taskWait"));
    expect(q(".slot__builtin-next")[0]?.textContent).toBe(t("auto.run.body.taskWaitNext"));
    // Waiting is not carrying out: what it would do once it finds one is not said as if it were.
    expect(q(".slot__builtin-does")).toHaveLength(0);
  });

  it("says what a built-in does while Amenbo carries it out, and not once it is done (AMB-T-5753)", async () => {
    await mount();
    await arrive({ step: undefined, builtin: builtin({ key: "cut_worktree" }) });

    expect(q(".slot__builtin-does")[0]?.textContent).toBe(t("auto.bi.cutWorktree.does"));

    await arrive({ step: undefined, builtin: builtin({ key: "cut_worktree", finished: true }) });
    expect(q(".slot__builtin-does")).toHaveLength(0);
  });

  it("draws a script step's terminal read-only in place of a card, and does not call it a built-in (AMB-D-1016)", async () => {
    await mount();
    const script = builtin({ name: "眠る", key: "", program: "/opt/tools/sleep.sh" });
    await arrive({ step: undefined, builtin: script, session: "script-1" });

    expect(card()).toHaveLength(0);
    expect(q(".plate__builtin")[0]?.hidden).toBe(true);
    const start = hoisted.opened[hoisted.opened.length - 1]!;
    expect(start.session).toBe("script-1");
    expect(start.readOnly).toBe(true);
    // Nothing reads what would be written to it: no box, no band, no way to hand it a path.
    expect(q(".compose")).toHaveLength(0);
    expect(q(".panerow")).toHaveLength(0);
    expect(q(".slot__more")).toHaveLength(0);

    // Told again once its program has ended, with the same terminal: the pane stands as it is.
    const openings = hoisted.opened.length;
    await arrive({ step: undefined, builtin: { ...script, finished: true, exitName: "完了" }, session: "script-1" });
    expect(hoisted.opened).toHaveLength(openings);
    expect(card()).toHaveLength(0);
    expect(hoisted.ended).toEqual([]);
  });

  it("stops saying it waits once the run waiting is stopped, and says where it stopped (AMB-T-5753)", async () => {
    const went: unknown[][] = [];
    const nav: RefNav = { openRuns: (...args) => went.push(["runs", ...args]) };
    await act(async () => {
      root.render(
        createElement(RefNavProvider, {
          value: nav,
          children: createElement(WorkspaceFace, { onWindow: () => {}, note: null, projectId: 1 }),
        }),
      );
      await new Promise((r) => setTimeout(r, 0));
    });
    const waiting = builtin({ name: "タスクに着手する", key: "take_task", task: undefined, waiting: true, looksFor: "status:todo" });
    await arrive({ step: undefined, builtin: waiting });

    hoisted.cards = [runCard({ status: "canceled", waiting: true })];
    await arrive({ step: undefined, builtin: waiting });

    expect(q(".slot__builtin-spin")).toHaveLength(0);
    expect(q(".filterchips")).toHaveLength(0);
    expect(q(".slot__runbody-line")[0]?.textContent).toBe(
      tf("auto.run.body.canceled", { step: builtinWord("take_task", "タスクに着手する") }),
    );
    const see = [...q(".slot__runbody-see")].find((one) => one.textContent === t("auto.run.seeHistory"))!;
    await act(async () => see.click());
    expect(went).toEqual([["runs", 1, "history"]]);
  });

  it("says a run completed reached the end, in place of the last built-in's tick (AMB-T-5753)", async () => {
    await mount();
    await arrive({ step: undefined, builtin: builtin({ key: "close_task", name: "タスクを閉じる", finished: true }) });

    hoisted.cards = [runCard({ status: "completed" })];
    await arrive({ step: undefined, builtin: builtin({ key: "close_task", name: "タスクを閉じる", finished: true }) });

    expect(q(".slot__builtin-done")).toHaveLength(0);
    expect(q(".slot__runbody")[0]?.getAttribute("data-status")).toBe("completed");
    expect(q(".slot__runbody-line")[0]?.textContent).toBe(
      tf("auto.run.body.completed", { step: builtinWord("close_task", "タスクを閉じる") }),
    );
  });

  it("says when its time comes while the built-in that waits holds its step (AMB-D-983)", async () => {
    await mount();
    const at = "2026-09-26T12:34:56Z";
    await arrive({ step: undefined, builtin: builtin({ name: "待つ", key: "wait", heldUntil: at }) });

    expect(q(".slot__builtin-spin")).toHaveLength(1);
    expect(q(".slot__builtin-until")[0]?.textContent).toBe(tf("auto.run.heldUntil", { at: exactLabel(at) }));

    await arrive({ step: undefined, builtin: builtin({ name: "待つ", key: "wait", finished: true, exitName: "完了" }) });

    // Done waiting, it says so by the tick and the way out, and no longer when.
    expect(q(".slot__builtin-until")).toHaveLength(0);
    expect(q(".slot__builtin-done")).toHaveLength(1);
  });

  it("names the second built-in in the row above when two come one after the other (AMB-T-5550)", async () => {
    await mount();
    await arrive({ step: undefined, builtin: builtin({ placement: 21, name: "タスクに着手する", key: "take_task" }) });
    await arrive({
      step: undefined,
      builtin: builtin({ placement: 21, name: "タスクに着手する", key: "take_task", finished: true }),
    });
    await arrive({ step: undefined, builtin: builtin({ placement: 22, name: "タスクを閉じる", key: "close_task" }) });

    // One pane and one card, and the row above it is about the built-in now standing there.
    expect(panes()).toHaveLength(1);
    expect(card()).toHaveLength(1);
    expect(q(".plate__step b")).toHaveLength(1);
    expect(q(".plate__step b")[0]?.textContent).toBe(builtinWord("close_task", "タスクを閉じる"));
  });

  it("names the next built-in when two come one after the other from the same spot", async () => {
    // The steps of one placed action all carry that action's spot, so the spot cannot tell them apart:
    // the execution row does.
    await mount();
    const merge = { placement: 276, name: "main をマージする", key: "merge_main" };
    const close = { placement: 276, name: "タスクを閉じる", key: "close_task" };
    await arrive({ step: undefined, builtin: builtin(merge) });
    await arrive({ step: undefined, builtin: builtin({ ...merge, runStep: 41, finished: true }) });
    await arrive({ step: undefined, builtin: builtin(close) });
    expect(q(".plate__step b")[0]?.textContent).toBe(builtinWord("close_task", "タスクを閉じる"));

    await arrive({ step: undefined, builtin: builtin({ ...close, runStep: 42, finished: true }) });

    expect(panes()).toHaveLength(1);
    expect(card()).toHaveLength(1);
    expect(q(".plate__step b")).toHaveLength(1);
    expect(q(".plate__step b")[0]?.textContent).toBe(builtinWord("close_task", "タスクを閉じる"));
  });

  it("takes up the next script's terminal when two come one after the other from the same spot", async () => {
    await mount();
    const first = builtin({ placement: 276, runStep: 41, name: "テストを回す", key: "", program: "/opt/tools/test.sh" });
    await arrive({ step: undefined, builtin: first, session: "script-1" });
    await arrive({ step: undefined, builtin: { ...first, finished: true, exitName: "完了" }, session: "script-1" });

    const second = builtin({ placement: 276, runStep: 42, name: "ビルドする", key: "", program: "/opt/tools/build.sh" });
    await arrive({ step: undefined, builtin: second, session: "script-2" });

    expect(panes()).toHaveLength(1);
    expect(hoisted.opened[hoisted.opened.length - 1]!.session).toBe("script-2");
    expect(q(".plate__step b")).toHaveLength(1);
    expect(q(".plate__step b")[0]?.textContent).toBe("ビルドする");
  });

  it("draws the same step as a new card when a loop comes round to it again", async () => {
    await mount();
    const cut = { placement: 276, name: "worktree を切る", key: "worktree_cut" };
    await arrive({ step: undefined, builtin: builtin(cut) });
    await arrive({ step: undefined, builtin: builtin({ ...cut, runStep: 41, finished: true }) });
    const once = card()[0];

    await arrive({ step: undefined, builtin: builtin(cut) });

    // The tick of the first round is gone: the card standing is the second round, still at it.
    expect(card()).toHaveLength(1);
    expect(card()[0]).not.toBe(once);
    expect(q(".slot__builtin-spin")).toHaveLength(1);
    const again = card()[0];

    await arrive({ step: undefined, builtin: builtin({ ...cut, runStep: 52, finished: true }) });
    expect(card()[0]).toBe(again);
  });

  it("builds nothing again between a built-in told before it is carried out and once it has been", async () => {
    await mount();
    await arrive({ step: undefined, builtin: builtin() });
    const before = card()[0];
    const row = q(".plate__step b")[0];

    await arrive({ step: undefined, builtin: builtin({ runStep: 41, finished: true }) });

    expect(card()[0]).toBe(before);
    expect(q(".plate__step b")[0]).toBe(row);
    expect(q(".slot__builtin-done")).toHaveLength(1);
  });

  it("builds nothing again while the built-in that waits is told before, held and done (AMB-D-983)", async () => {
    await mount();
    const wait = { name: "待つ", key: "wait" };
    await arrive({ step: undefined, builtin: builtin(wait) });
    const before = card()[0];

    await arrive({ step: undefined, builtin: builtin({ ...wait, runStep: 41, heldUntil: "2026-09-26T12:34:56Z" }) });
    expect(card()[0]).toBe(before);

    await arrive({ step: undefined, builtin: builtin({ ...wait, runStep: 41, finished: true, exitName: "完了" }) });
    expect(card()[0]).toBe(before);
    expect(q(".slot__builtin-done")).toHaveLength(1);
  });

  it("gives the pane back to a terminal when the next step arrives", async () => {
    await mount();
    await arrive({ step: undefined, builtin: builtin() });

    await arrive({ step: step({ runStep: 2, session: "step-2" }) });

    expect(panes()).toHaveLength(1);
    expect(card()).toHaveLength(0);
    expect(hoisted.opened[hoisted.opened.length - 1]!.session).toBe("step-2");
  });

  it("stands for a built-in told before the face was up", async () => {
    hoisted.standing = [{ run: 7, project: 1, builtin: builtin(), missing: [] }];
    await mount();

    expect(panes()).toHaveLength(1);
    expect(card()).toHaveLength(1);
  });
});

describe("the pane a launch is drawn in", () => {
  /** Put a step of the seat `run` of launch 3 through the road the host tells the window on. */
  async function seat(run: number, session: string) {
    await arrive({ run, launch: 3, step: step({ runStep: run * 10, session }) });
  }

  /** Re-render the face asked to go to the seat `run` of launch 3 (`openIn`). */
  async function goTo(run: number, nth: number) {
    await act(async () => {
      root.render(createElement(WorkspaceFace, {
        onWindow: () => {},
        note: null,
        projectId: 1,
        openIn: { project: 1, pane: "launch-3", run, launch: 3, nth },
      }));
      await new Promise((r) => setTimeout(r, 0));
    });
  }

  it("is one pane for every seat of the launch, whose terminals go by their runs", async () => {
    await mount();
    await seat(7, "step-7");
    await seat(8, "step-8");

    expect(panes()).toHaveLength(1);
    expect(panes()[0]!.getAttribute("data-hand")).toBe("launch-3");
    // The pane's id is the launch's; the terminal is still named after its run, which is what the
    // host keeps the agent's home against (`crate::pane_home`).
    const start = hoisted.opened[hoisted.opened.length - 1]!;
    expect(start.frame).toBe("run-7");
    // A step on another seat does not swap the terminal in front of the reader.
    expect(start.session).toBe("step-7");
  });

  it("puts the seat gone to in front, in the same place and with that seat's terminal", async () => {
    await mount();
    await seat(7, "step-7");
    await seat(8, "step-8");

    await goTo(8, 1);
    expect(panes()).toHaveLength(1);
    expect(worked()).toBe("launch-3");
    const start = hoisted.opened[hoisted.opened.length - 1]!;
    expect(start.frame).toBe("run-8");
    expect(start.session).toBe("step-8");
    expect(start.runStep).toBe(80);
  });

  it("stands the launch's pane with the seat gone to in front, where none stands yet", async () => {
    await mount();
    await goTo(9, 1);
    expect(panes()).toHaveLength(1);
    expect(panes()[0]!.getAttribute("data-hand")).toBe("launch-3");

    // The seat's step lands in that pane rather than in a second one.
    await seat(9, "step-9");
    expect(panes()).toHaveLength(1);
    expect(hoisted.opened[hoisted.opened.length - 1]!.session).toBe("step-9");
  });

  // The seat in front was turned to its terminal, its round is over, and the launch starts another:
  // the pane goes back to the roles, where the new round is seen, and the new round's terminal is not
  // put in front by itself.
  it.each(["completed", "failed", "canceled"] as const)(
    "goes back to the roles as a new round starts once the round in front has %s",
    async (status) => {
      await mount();
      await seat(7, "step-7");
      await act(async () => showTerminalOf(7));
      expect(faceOf(7)).toBe("terminal");

      hoisted.fetched = [runCard({ run: 7, status })];
      await seat(8, "step-8");
      expect(faceOf(7)).toBe("roles");
      expect(container.querySelector(".runroles")).not.toBeNull();
      expect(hoisted.opened[hoisted.opened.length - 1]!.frame).toBe("run-7");
    },
  );

  it("keeps the terminal in front while its round is still going or held", async () => {
    await mount();
    await seat(7, "step-7");
    await act(async () => showTerminalOf(7));

    hoisted.fetched = [runCard({ run: 7, status: "running" })];
    await seat(8, "step-8");
    expect(faceOf(7)).toBe("terminal");
    expect(container.querySelector(".runroles")).toBeNull();

    hoisted.fetched = [runCard({ run: 7, status: "paused" })];
    await seat(9, "step-9");
    expect(faceOf(7)).toBe("terminal");
  });

  it("does not turn the pane back for a later step of a round already started", async () => {
    await mount();
    await seat(7, "step-7");
    hoisted.fetched = [runCard({ run: 7, status: "completed" })];
    await seat(8, "step-8");
    // The reader turns back to the round that is over, and the new round goes on to its next step.
    await act(async () => showTerminalOf(7));
    await arrive({ run: 8, launch: 3, step: step({ runStep: 81, session: "step-8b" }) });
    expect(faceOf(7)).toBe("terminal");
  });

  // A role that takes a task works one round per task inside the same run, which stays running: the
  // round in front is over once the run leaves its task, and the pane goes back to the roles there.
  it("goes back to the roles as the run in front leaves its task for the next round", async () => {
    await mount();
    await seat(7, "step-7");
    await act(async () => showTerminalOf(7));
    // The round closes its task, and the run goes on to take the next one.
    await arrive({ run: 7, launch: 3, step: undefined, builtin: builtin({ key: "close_task", runStep: 71 }) });
    expect(faceOf(7)).toBe("terminal");
    await arrive({
      run: 7,
      launch: 3,
      step: undefined,
      builtin: builtin({ name: "タスクに着手する", key: "take_task", task: undefined }),
    });
    expect(faceOf(7)).toBe("roles");
    expect(container.querySelector(".runroles")).not.toBeNull();

    // The reader turns to the new round's terminal: taking its task and going on does not turn it back.
    await act(async () => showTerminalOf(7));
    const next = { id: 5253, ref: "AMB-T-5253", title: "ペインのフッタを描く", seq: 2 };
    await arrive({
      run: 7,
      launch: 3,
      step: undefined,
      builtin: builtin({ name: "タスクに着手する", key: "take_task", task: next, runStep: 72, finished: true }),
    });
    await arrive({ run: 7, launch: 3, step: step({ runStep: 73, session: "step-7b", task: next }) });
    expect(faceOf(7)).toBe("terminal");
  });

  it("goes back to the roles where the run in front is told its next task taken at once", async () => {
    await mount();
    await seat(7, "step-7");
    await act(async () => showTerminalOf(7));
    const next = { id: 5253, ref: "AMB-T-5253", title: "ペインのフッタを描く", seq: 2 };
    await arrive({ run: 7, launch: 3, step: step({ runStep: 71, session: "step-7b", task: next }) });
    expect(faceOf(7)).toBe("roles");
  });

  it("draws no band for a failed seat: no one run speaks for the launch", async () => {
    // The seat in front failed. On a run's own pane that is a band under the row; on a launch's it
    // would speak for one failure of the launch's and stay once seen (`AMB-D-1141`).
    hoisted.cards = [runCard({ status: "failed", stoppedReason: "halted", exitName: "*" })];
    await mount();
    await seat(7, "step-7");

    expect(panes()[0]!.getAttribute("data-hand")).toBe("launch-3");
    expect(q(".slot__band")).toHaveLength(0);
    expect(q(".slot__bandact")).toHaveLength(0);
  });

  it("stands the launch's pane with its roles where Start found no task and opened no run", async () => {
    // Every role waits with nobody at work and no task to take.
    const idle = (id: number, name: string, headcount: number) => ({
      role: id, name, defined: headcount, headcount, underWay: 0, toLetGo: 0, held: false,
      runs: [], waiting: 0, firstWaiting: [], atRunLimit: false, priority: id,
    });
    hoisted.launch = {
      launch: 3, project: 1, automation: 3, automationName: "サンプル制作チーム", version: 1, status: "running",
      maxHeadcount: 10, maxRunLimit: 100, prioritized: false, definedPrioritized: false, definedPriorityOrder: [1, 2],
      underWay: 0, attention: [], roles: [idle(1, "エンジニア", 2), idle(2, "レビュアー", 1)],
    };
    await mount();
    await act(async () => {
      root.render(createElement(WorkspaceFace, {
        onWindow: () => {},
        note: null,
        projectId: 1,
        openIn: { project: 1, pane: "launch-3", launch: 3, nth: 1 },
      }));
      await new Promise((r) => setTimeout(r, 0));
    });

    expect(panes()).toHaveLength(1);
    expect(panes()[0]!.getAttribute("data-hand")).toBe("launch-3");
    expect(worked()).toBe("launch-3");
    // The launch's header, and its roles on the bar by name and headcount.
    expect(container.querySelector(".launchhead")).not.toBeNull();
    const roles = [...container.querySelectorAll(".runroles__idleone")].map((one) => one.textContent);
    expect(roles).toEqual([
      `エンジニア${tf("auto.run.roles.headcount", { n: 2 })}`,
      `レビュアー${tf("auto.run.roles.headcount", { n: 1 })}`,
    ]);
    // No terminal to open by hand, and none is started.
    expect(container.querySelector(".slot__open")).toBeNull();
    expect(container.querySelector(".runterm")).toBeNull();
    expect(hoisted.opened).toHaveLength(0);

    // The first seat to arrive is put in front of that same pane.
    await seat(7, "step-7");
    expect(panes()).toHaveLength(1);
    const start = hoisted.opened[hoisted.opened.length - 1]!;
    expect(start.frame).toBe("run-7");
    expect(start.session).toBe("step-7");
  });
});

// **The header of a launch's pane** (`./LaunchHead`): the launch and the moves made on the whole of it,
// and nothing of any one run (`AMB-D-1141`). Its moves are the launch's — pause every seat once its task
// is over, pick it up again, stop it — and a seat's own moves are not drawn beside them. Under it, what
// needs a person's hand. At its end, "⋯" opens the launch's menu: the run limit for this launch alone.
describe("the header of a launch's pane", () => {
  /** Launch 3 with two roles: three in the first, one working and one waiting for a task to turn up, and
   *  two in the second, one paused. */
  function launchState(over: Partial<AutomationLaunchStateDto> = {}): AutomationLaunchStateDto {
    const role = (id: number, name: string, headcount: number, runs: AutomationRunCardDto[]) => ({
      role: id, name, defined: headcount, headcount, underWay: runs.length, toLetGo: 0, held: false, runs,
      waiting: 0, firstWaiting: [], atRunLimit: false, priority: id,
    });
    return {
      launch: 3,
      project: 1,
      automation: 3,
      automationName: "サンプル制作チーム",
      version: 1,
      status: "running",
      maxHeadcount: 10,
      maxRunLimit: 100,
      prioritized: false,
      definedPrioritized: false,
      definedPriorityOrder: [1, 2],
      underWay: 0,
      attention: [],
      roles: [
        role(1, "エンジニア", 3, [runCard({ run: 7, launch: 3 }), runCard({ run: 8, launch: 3, waiting: true })]),
        role(2, "レビュアー", 2, [runCard({ run: 9, launch: 3, status: "paused" })]),
      ],
      ...over,
    };
  }
  const head = () => container.querySelector<HTMLElement>(".launchhead");
  const button = (word: string) =>
    [...head()!.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === word);
  async function press(word: string) {
    await act(async () => {
      button(word)!.click();
      await new Promise((r) => setTimeout(r, 0));
    });
  }
  async function standLaunch() {
    await mount();
    await arrive({ run: 7, launch: 3, step: step({ runStep: 70, session: "step-7" }) });
  }
  /** The pane stood up afresh on the launch as it now is: the mock answers `useLaunchState` without
   *  telling anyone it changed, and the pane is drawn again only when its props change. */
  async function again(state: AutomationLaunchStateDto) {
    act(() => root.unmount());
    root = createRoot(container);
    hoisted.launch = state;
    await standLaunch();
  }

  it("says the launch and where it stands, and nothing of the seat in front", async () => {
    hoisted.launch = launchState();
    await standLaunch();
    expect(head()).not.toBeNull();
    expect(head()!.querySelector(".launchhead__chip--auto")!.textContent).toBe(t("face.auto"));
    expect(head()!.querySelector(".launchhead__name")!.textContent).toBe("サンプル制作チーム");
    expect(head()!.querySelector(".launchhead__chip--run")!.textContent).toBe(t("auto.launch.running"));
    // How many are at work is the roles' to say, each its own.
    expect(head()!.textContent).not.toContain("/");
    // The header stands in the pane's row, and the seat's row is not drawn under it: its run's number,
    // step and time are on its own row in the roles.
    const bar = container.querySelector<HTMLElement>(".slot__bar")!;
    expect(head()!.parentElement).toBe(bar);
    expect(bar.querySelector<HTMLElement>(".plate")!.hidden).toBe(true);
    // The seat's own moves are not drawn on the launch's pane.
    expect(container.querySelector(".slot__runacts")).toBeNull();
  });

  it("pauses every seat once its task is over, says how many have stopped, and resumes from either", async () => {
    hoisted.launch = launchState();
    await standLaunch();
    expect(button(t("auto.launch.pauseAll"))!.getAttribute("aria-pressed")).toBe("false");
    // The short label leaves when it stops to the tooltip.
    expect(button(t("auto.launch.pauseAll"))!.title).toBe(t("auto.launch.pauseAllHint"));
    await press(t("auto.launch.pauseAll"));
    expect(hoisted.launchMoves).toEqual(["pause 3"]);

    // One seat still works its task: the one waiting for a task and the paused one have stopped.
    await again(launchState({ status: "paused" }));
    expect(head()!.querySelector(".launchhead__chip--hold")!.textContent).toBe(tf("auto.launch.pausing", { n: 2, m: 3 }));
    expect(head()!.querySelector(".launchhead__chip--run")).toBeNull();
    expect(button(t("auto.launch.resume")), "resume offered while a seat still works").toBeUndefined();
    const unpause = button(t("auto.launch.unpause"))!;
    expect(unpause.getAttribute("aria-pressed")).toBe("true");
    expect(unpause.hasAttribute("title"), "no tooltip once paused").toBe(false);
    await press(t("auto.launch.unpause"));
    expect(hoisted.launchMoves).toEqual(["pause 3", "resume 3"]);

    // Every seat has stopped.
    const stopped = launchState({ status: "paused" });
    await again({
      ...stopped,
      roles: stopped.roles.map((role) => ({ ...role, runs: role.runs.map((run) => ({ ...run, status: "paused" as const })) })),
    });
    expect(head()!.querySelector(".launchhead__chip--hold")!.textContent).toBe(t("auto.launch.paused"));
    await press(t("auto.launch.resume"));
    expect(hoisted.launchMoves).toEqual(["pause 3", "resume 3", "resume 3"]);
  });

  it("says under the header what needs a person's hand, the stopped tasks first, and nothing where none does", async () => {
    hoisted.launch = launchState();
    await standLaunch();
    expect(container.querySelector(".launchattn"), "a band with nothing in it").toBeNull();

    await again(launchState({
      attention: [
        { kind: "stopped", task: 150, taskRef: "AMB-T-150", title: "ステージ3の BGM を作る", role: 1, run: 7, runTask: 70, incident: 231, incidentRef: "AMB-T-231" },
        { kind: "awaits_person", task: 198, taskRef: "AMB-T-198", title: "ステージ2の当たり判定", role: 2, run: 9, stepName: "どちらの案にするか決める" },
      ],
    }));
    const band = container.querySelector<HTMLElement>(".launchattn")!;
    expect(band.getAttribute("role")).toBe("status");
    expect(container.querySelector(".slot__bar")!.nextElementSibling, "the band is not straight under the header").toBe(band);
    const rows = [...band.querySelectorAll<HTMLElement>(".launchattn__row")];
    expect(rows.map((one) => one.querySelector(".launchattn__kind")?.textContent)).toEqual([
      t("auto.launch.attn.stopped"),
      t("auto.launch.attn.asks"),
    ]);
    expect(rows.map((one) => one.querySelector(".launchattn__what")?.textContent)).toEqual([
      tf("auto.launch.attn.seat", { what: "AMB-T-150 ステージ3の BGM を作る", role: "エンジニア" }),
      tf("auto.launch.attn.seat", { what: "AMB-T-198 ステージ2の当たり判定", role: "レビュアー" }),
    ]);
    expect(rows[0]!.querySelector(".launchattn__why")?.textContent).toBe(tf("auto.launch.attn.until", { ref: "AMB-T-231" }));
    expect(rows[0]!.querySelector(".launchattn__go")?.textContent).toBe(tf("auto.launch.attn.openTask", { ref: "AMB-T-231" }));
    expect(rows[1]!.querySelector(".launchattn__go")?.textContent).toBe(t("auto.launch.attn.openSeat"));
  });

  it("asks before it stops the launch, and stops nothing where the answer is no", async () => {
    hoisted.launch = launchState();
    await standLaunch();
    hoisted.says = false;
    await press(t("auto.launch.stop"));
    expect(hoisted.launchMoves).toEqual([]);
    hoisted.says = true;
    await press(t("auto.launch.stop"));
    expect(hoisted.launchMoves).toEqual(["stop 3"]);
  });

  it("draws no move once the launch has ended", async () => {
    hoisted.launch = launchState({ status: "ended" });
    await standLaunch();
    expect(head()!.querySelector(".launchhead__name")!.textContent).toBe("サンプル制作チーム");
    expect(head()!.querySelector(".launchhead__hold")).toBeNull();
    expect(head()!.querySelector(".btn--danger")).toBeNull();
    expect(head()!.querySelector(".runroles__more"), "a menu on a launch that has ended").toBeNull();
  });

  const panel = () => document.querySelector<HTMLElement>(".runmenu");
  async function openMenu() {
    await act(async () => {
      head()!.querySelector<HTMLButtonElement>(".runroles__more")!.click();
      await new Promise((r) => setTimeout(r, 0));
    });
  }
  const inMenu = (label: string) =>
    [...panel()!.querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => b.getAttribute("aria-label") === label || b.textContent === label,
    );
  async function pressIn(label: string) {
    await act(async () => {
      inMenu(label)!.click();
      await new Promise((r) => setTimeout(r, 0));
    });
  }

  it("opens the launch's menu from its \"⋯\", with no limit by default, set at the headcounts added up", async () => {
    hoisted.launch = launchState({ underWay: 3 });
    await standLaunch();
    const more = head()!.querySelector<HTMLButtonElement>(".runroles__more")!;
    expect(more.getAttribute("aria-label")).toBe(t("auto.run.limit.menu"));
    await openMenu();
    expect(panel()!.getAttribute("aria-label")).toBe(t("auto.run.limit.menu"));
    expect(panel()!.querySelector(".menu__head")!.textContent).toBe(t("auto.run.limit.menu"));
    expect(panel()!.querySelector(".menu__label")!.textContent).toBe(t("auto.run.limit.title"));
    expect(panel()!.textContent).toContain(t("auto.run.limit.none"));
    expect(panel()!.textContent).toContain(t("auto.run.limit.definedNone"));
    expect(panel()!.textContent).toContain(tf("auto.run.limit.underWay", { n: 3 }));
    expect(panel()!.querySelector(".stepper")).toBeNull();
    expect(inMenu(t("auto.run.limit.reset")), "a way back to where it already is").toBeUndefined();
    await pressIn(t("auto.run.limit.set"));
    expect(hoisted.launchMoves).toEqual(["limit 3 5"]);
  });

  const limitBox = () => panel()!.querySelector<HTMLElement>(".stepper")!;
  const limitApply = () => panel()!.querySelector<HTMLButtonElement>(".menu__apply")!;
  const limitChange = () => panel()!.querySelector(".menu__change");
  const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  const typeLimit = (text: string) => act(() => {
    const box = limitBox().querySelector("input")!;
    setValue.call(box, text);
    box.dispatchEvent(new Event("input", { bubbles: true }));
  });

  it("steps this launch's limit between 1 and the cap, writing it only on Apply, and leaves the menu open", async () => {
    hoisted.launch = launchState({ runLimit: 2, definedRunLimit: 4 });
    await standLaunch();
    await openMenu();
    expect(limitBox().getAttribute("aria-label")).toBe(t("auto.run.limit.of"));
    expect(limitBox().querySelector("input")!.value).toBe("2");
    expect(panel()!.textContent).toContain(tf("auto.run.limit.defined", { n: 4 }));
    expect(limitApply().textContent).toBe(t("auto.run.roles.menuApply"));
    expect(limitApply().disabled, "Apply on the launch's own limit").toBe(true);
    expect(limitChange()).toBeNull();

    await pressIn(t("auto.side.headcountMore"));
    await pressIn(t("auto.side.headcountMore"));
    expect(hoisted.launchMoves, "a step reached the launch").toEqual([]);
    expect(limitBox().querySelector("input")!.value).toBe("4");
    expect(limitChange()!.textContent).toBe(tf("auto.run.limit.change", { from: 2, to: 4 }));
    expect(limitApply().disabled).toBe(false);

    await pressIn(t("auto.run.roles.menuApply"));
    expect(hoisted.launchMoves).toEqual(["limit 3 4"]);
    expect(panel()).not.toBeNull();

    await again(launchState({ runLimit: 1, definedRunLimit: 1 }));
    await openMenu();
    expect(inMenu(t("auto.side.headcountLess"))!.disabled).toBe(true);
    expect(inMenu(t("auto.run.limit.reset")), "a way back to where it already is").toBeUndefined();
  });

  it("takes a typed limit, writes it only on Apply, and cannot apply one out of the bounds", async () => {
    hoisted.launch = launchState({ runLimit: 2 });
    await standLaunch();
    await openMenu();
    act(() => limitBox().querySelector("input")!.focus());
    for (const text of ["7", "101", "0", "abc", ""]) {
      typeLimit(text);
      expect(hoisted.launchMoves, text).toEqual([]);
      if (text === "7") {
        expect(limitApply().disabled).toBe(false);
        expect(limitChange()!.textContent).toBe(tf("auto.run.limit.change", { from: 2, to: 7 }));
      } else {
        expect(limitApply().disabled, text).toBe(true);
        expect(limitChange(), text).toBeNull();
      }
    }
    typeLimit("8");
    await pressIn(t("auto.run.roles.menuApply"));
    expect(hoisted.launchMoves).toEqual(["limit 3 8"]);
  });

  it("takes this launch's limit off and puts it back at the default with one press each", async () => {
    hoisted.launch = launchState({ runLimit: 2, definedRunLimit: 4 });
    await standLaunch();
    await openMenu();
    await pressIn(t("auto.run.limit.clear"));
    await pressIn(t("auto.run.limit.reset"));
    expect(hoisted.launchMoves).toEqual(["limit 3 null", "limit back 3"]);
  });

  // The ranking of the launch's roles, under the limit (`AMB-D-1267`): moved in the menu alone, and
  // written whole on "Apply".
  const ranked = () => [...panel()!.querySelectorAll(".priolist__name")].map((one) => one.textContent);
  const rankBox = () => panel()!.querySelector<HTMLInputElement>(".launchmenu__priority input[type=checkbox]")!;
  const rankApply = () => inMenu(t("auto.run.priority.apply"))!;
  const rankDiscard = () => inMenu(t("auto.run.priority.discard"))!;
  async function tick() {
    await act(async () => {
      rankBox().click();
      await new Promise((r) => setTimeout(r, 0));
    });
  }
  async function moveDown(name: string) {
    await act(async () => {
      const row = [...panel()!.querySelectorAll<HTMLElement>(".priolist__row")]
        .find((one) => one.querySelector(".priolist__name")!.textContent === name)!;
      [...row.querySelectorAll<HTMLButtonElement>("button")]
        .find((b) => b.getAttribute("aria-label") === t("auto.side.priorityDown"))!.click();
      await new Promise((r) => setTimeout(r, 0));
    });
  }

  it("ranks this launch's roles under the limit, writing whether and the order together only on Apply", async () => {
    hoisted.launch = launchState();
    await standLaunch();
    await openMenu();
    const sec = panel()!.querySelector(".launchmenu__priority")!;
    expect(sec.previousElementSibling!.querySelector(".menu__label")!.textContent, "under the limit").toBe(t("auto.run.limit.title"));
    expect(sec.textContent).toContain(t("auto.side.prioritized"));
    expect(rankBox().checked).toBe(false);
    expect(panel()!.querySelector(".priolist"), "a list while the roles are not ranked").toBeNull();
    expect(sec.textContent).toContain(tf("auto.run.priority.count", { n: 2 }));
    expect([rankApply().disabled, rankDiscard().disabled]).toEqual([true, true]);
    expect(inMenu(t("auto.run.priority.reset")), "a way back to where it already is").toBeUndefined();

    await tick();
    expect(ranked()).toEqual(["エンジニア", "レビュアー"]);
    await moveDown("エンジニア");
    expect(ranked()).toEqual(["レビュアー", "エンジニア"]);
    expect(hoisted.launchMoves, "a move reached the launch").toEqual([]);
    expect([rankApply().disabled, rankDiscard().disabled]).toEqual([false, false]);
    expect(inMenu(t("auto.run.priority.reset"))).toBeDefined();

    await pressIn(t("auto.run.priority.apply"));
    expect(hoisted.launchMoves).toEqual(["priority 3 true 2,1"]);
    expect(panel()).not.toBeNull();
  });

  it("puts the menu back at the launch's on Discard, and forgets what was moved once closed unapplied", async () => {
    hoisted.launch = launchState({ prioritized: true, definedPrioritized: true });
    await standLaunch();
    await openMenu();
    expect(ranked()).toEqual(["エンジニア", "レビュアー"]);
    await moveDown("エンジニア");
    await pressIn(t("auto.run.priority.discard"));
    expect(ranked()).toEqual(["エンジニア", "レビュアー"]);
    expect(rankApply().disabled).toBe(true);

    await moveDown("エンジニア");
    await tick();
    expect(panel()!.querySelector(".priolist"), "the list while unticked").toBeNull();
    await openMenu();
    expect(panel(), "the menu closed on its \"⋯\"").toBeNull();
    await openMenu();
    expect(rankBox().checked).toBe(true);
    expect(ranked()).toEqual(["エンジニア", "レビュアー"]);
    expect(hoisted.launchMoves).toEqual([]);
  });

  it("puts the definition's ranking in the menu on Back to the default, written only on Apply", async () => {
    hoisted.launch = launchState({
      prioritized: false,
      definedPrioritized: true,
      definedPriorityOrder: [2, 1],
    });
    await standLaunch();
    await openMenu();
    await pressIn(t("auto.run.priority.reset"));
    expect(rankBox().checked).toBe(true);
    expect(ranked()).toEqual(["レビュアー", "エンジニア"]);
    expect(inMenu(t("auto.run.priority.reset")), "a way back once there").toBeUndefined();
    expect(hoisted.launchMoves).toEqual([]);
    await pressIn(t("auto.run.priority.apply"));
    expect(hoisted.launchMoves).toEqual(["priority 3 true 2,1"]);
  });

  it("is not drawn on a run's own pane", async () => {
    hoisted.launch = launchState();
    await mount();
    await arrive();
    expect(head()).toBeNull();
    // With no header over it, the run's row is headed with the mark and the automation's name.
    expect(container.querySelector<HTMLElement>(".slot__bar .plate__auto")!.hidden).toBe(false);
    expect(container.querySelector<HTMLElement>(".slot__bar .plate__name")!.hidden).toBe(false);
  });
});
