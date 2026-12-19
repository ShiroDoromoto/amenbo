// @vitest-environment jsdom
// A launch's pane reads its launch again only while it is on the screen.
//
// Every page of the workspace stays mounted, and the workspace stays mounted behind the ledger, so a pane
// nobody is looking at hears every write to the store. Reading its launch for each of them costs more the more
// launches are going. What is counted here is the command itself, on the real face with its pages and the real
// hooks; the pane is stood in for, down to the reads it makes, with the real header and the real desks' reckoning
// in it, so that what a pane come back to draws is seen too.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const hoisted = vi.hoisted(() => ({
  /** The launches asked for, in order. */
  asked: [] as number[],
  /** Where each launch stands; one missing here is gone. */
  launches: new Map<number, string>(),
}));

vi.mock("./TerminalPane", async () => {
  const { useLaunchGone, useLaunchState } = await import("../core/automations");
  const { LaunchAttention, LaunchHead } = await import("./LaunchHead");
  const { desksOf } = await import("./RunPicture");
  return {
    TerminalPane: ({ launch }: { launch: number }) => {
      const state = useLaunchState(launch);
      const gone = useLaunchGone(launch);
      return createElement(
        "div",
        {
          "data-launch": launch,
          "data-says": gone ? "gone" : (state?.status ?? ""),
          "data-desks": state === null ? "" : desksOf(state, null).desks.length,
        },
        createElement(LaunchHead, { launch, project: 1 }),
        createElement(LaunchAttention, { launch }),
      );
    },
  };
});

vi.mock("../talk/automationStep", () => ({
  onStep: () => () => {},
  standingSteps: () => Promise.resolve([]),
}));

// Three launches at a whole page each, so three pages.
vi.mock("../talk/frames", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../talk/frames")>()),
  frameNames: async () => new Map(),
  nameFrame: async () => new Map(),
  savedLayout: async () => ({
    project: 1,
    frames: [3, 4, 5].map((launch) => ({ id: `launch-${launch}`, project: 1, size: "whole" })),
  }),
  keepLayout: async () => {},
}));

vi.mock("../core/snapshot", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../core/snapshot")>()),
  inTauri: () => true,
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

vi.mock("../core/ipc", async (importOriginal) => {
  const real = await importOriginal<typeof import("../core/ipc")>();
  return {
    ...real,
    invoke: async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "pty_sessions") return [];
      if (cmd === "automation_launches_live") return [3, 4, 5].map((launch) => ({ launch, project: 1 }));
      if (cmd !== "automation_launch_state") return real.invoke(cmd, args);
      const launch = args!.launchId as number;
      hoisted.asked.push(launch);
      const status = hoisted.launches.get(launch);
      if (status === undefined) throw { code: "not_found", message_en: "no such launch" };
      // One run at work in the launch's one role, waiting for a person, until the launch ends.
      const going = status !== "ended";
      const run = { run: launch * 10, status: "running", waiting: false, pauseRequested: false, version: 1, passes: [] };
      return {
        launch, status, project: 1, automation: launch, automationName: `Nightly ${launch}`, version: 1,
        maxHeadcount: 10, maxRunLimit: 100, prioritized: false, definedPrioritized: false, definedPriorityOrder: [1],
        underWay: going ? 1 : 0,
        attention: going ? [{ kind: "awaits_person", run: run.run, role: 1, stepName: "check" }] : [],
        roles: [{
          role: 1, name: "Alice", defined: 1, headcount: 1, underWay: going ? 1 : 0, toLetGo: 0, held: false,
          runs: going ? [run] : [], waiting: 0, firstWaiting: [], atRunLimit: false, priority: 1,
        }],
      };
    },
  };
});

import { VisibleProvider } from "../core/visible";
import { invalidateScopes } from "../core/query";
import { WorkspaceFace } from "./WorkspaceFace";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

async function settle() {
  await act(async () => { await new Promise((r) => setTimeout(r, 0)); });
}

/** The face, in front or behind the ledger. */
async function face(visible: boolean) {
  await act(async () => {
    root.render(createElement(VisibleProvider, {
      visible,
      children: createElement(WorkspaceFace, { onWindow: () => {}, note: null, projectId: 1 }),
    }));
  });
  await settle();
}

async function goPage(n: number) {
  await act(async () => { container.querySelectorAll<HTMLElement>(".workspace__page")[n - 1]!.click(); });
  await settle();
}

/** A run and a task moving, as the change feed folds them, `times` over. */
async function writes(times: number) {
  for (let i = 0; i < times; i++) {
    act(() => invalidateScopes(new Set(["automationRuns", "tasks"])));
    await settle();
  }
}

const pane = (launch: number) => container.querySelector<HTMLElement>(`[data-launch="${launch}"]`)!;
const says = (launch: number) => pane(launch).dataset.says;

/** What the pane of `launch` draws of a launch still going, and its name. */
const drawn = (launch: number) => ({
  name: pane(launch).querySelector(".launchhead__name")?.textContent,
  running: pane(launch).querySelector(".launchhead__chip--run") !== null,
  presses: pane(launch).querySelectorAll(".launchhead__hold, .btn--danger, .runroles__more").length,
  attention: pane(launch).querySelectorAll(".launchattn__row").length,
  desks: pane(launch).dataset.desks,
});

beforeEach(async () => {
  localStorage.clear();
  window.innerWidth = 1600;
  hoisted.launches = new Map([[3, "running"], [4, "running"], [5, "running"]]);
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  await face(true);
  // Every page is looked at once, so nothing is left to catch up on, and the face is left on the first.
  for (const n of [1, 2, 3, 1]) await goPage(n);
  expect([3, 4, 5].map(says)).toEqual(["running", "running", "running"]);
  hoisted.asked = [];
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("a launch's pane off the screen", () => {
  it("does not read its launch on another page, however many there are, while the one on the screen does", async () => {
    await writes(3);
    expect(hoisted.asked).toEqual([3, 3, 3]);
  });

  it("reads its launch once when its page is gone to, and shows how it stands by then", async () => {
    hoisted.launches.set(4, "ended");
    hoisted.launches.delete(5);
    await writes(3);
    expect([says(4), says(5)]).toEqual(["running", "running"]);
    hoisted.asked = [];

    await goPage(2);
    expect(hoisted.asked).toEqual([4]);
    expect(says(4)).toBe("ended");

    await goPage(3);
    expect(hoisted.asked).toEqual([4, 5]);
    expect(says(5)).toBe("gone");
  });

  it("draws a launch that ended and went while it was unseen as over, not as it was last read", async () => {
    expect(drawn(5)).toEqual({ name: "Nightly 5", running: true, presses: 3, attention: 1, desks: "1" });
    hoisted.launches.set(4, "ended");
    hoisted.launches.delete(5);
    await writes(1);

    const over = { running: false, presses: 0, attention: 0, desks: "0" };
    await goPage(2);
    expect(drawn(4)).toEqual({ name: "Nightly 4", ...over });
    await goPage(3);
    expect(drawn(5)).toEqual({ name: "Nightly 5", ...over });
    // Read again while it is gone, it stays over.
    await writes(1);
    expect(drawn(5)).toEqual({ name: "Nightly 5", ...over });
  });

  it("reads no launch behind the ledger, and only the one on the screen once it is in front again", async () => {
    await face(false);
    hoisted.launches.set(3, "paused");
    await writes(3);
    expect(hoisted.asked).toEqual([]);

    await face(true);
    expect(hoisted.asked).toEqual([3]);
    expect(says(3)).toBe("paused");
  });
});
