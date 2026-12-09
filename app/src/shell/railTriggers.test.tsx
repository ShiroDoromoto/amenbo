// @vitest-environment jsdom
// What starts on its own, in the workspace's project sidebar (`AMB-D-1275`). Only the writes are
// stubbed; the list is handed in as core would answer it.
//
// What these guard: **a row is one trigger switched on**, with its name, its automation and when it
// files a task; **the third line says the first thing that applies** — starts waiting (and the run
// limit), then what holds it (a condition checked and not met among them), then the next start for
// one that starts on time, or when the condition is next checked for one that does not
// (`AMB-D-1276`); **the triggers switched off are counted, not listed**, beside "see all", which
// opens the "triggers" tab on this project; **"hold this project"
// holds this project's triggers and turns into "resume" while held**; and **a project with no
// trigger draws nothing** unless its triggers are held.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AutomationTriggerListDto, AutomationTriggerRowDto } from "../bindings/bindings";

const hoisted = vi.hoisted(() => ({
  /** Every write asked for, in order. */
  wrote: [] as string[],
}));

vi.mock("../core/automations", () => ({
  useTriggerList: () => null,
  holdTriggers: async (project: number | null, span: string) => {
    hoisted.wrote.push(`hold ${project} ${span}`);
  },
  resumeTriggers: async (project: number | null) => {
    hoisted.wrote.push(`resume ${project}`);
  },
}));

import { t, tf } from "../core/i18n";
import { formatTimeOfDay } from "../core/i18n/format";
import { RefNavProvider } from "../core/refNav";
import { RailTriggersOf } from "./RailTriggers";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
let opened: (number | null)[];

/** The clock the section reads: 13:31 on the reader's own day. */
const NOW = new Date(2026, 11, 9, 13, 31);
const at = (hours: number, minutes: number) => new Date(2026, 11, 9, hours, minutes).toISOString();

function row(over: Partial<AutomationTriggerRowDto> = {}, trigger: Partial<AutomationTriggerRowDto["trigger"]> = {}): AutomationTriggerRowDto {
  return {
    projectId: 1,
    projectName: "Alice's site",
    automationId: 7,
    automationName: "Articles",
    roleName: "Writer",
    trigger: {
      id: 11,
      enabled: true,
      name: "File the article work",
      when: { kind: "every", minutes: 30 },
      task: { kind: "fixed", title: "Write", notes: "" },
      values: [],
      nextAt: at(13, 32),
      ...trigger,
    },
    startsOnTime: true,
    held: { kind: "not_yet", nextAt: at(13, 32) },
    pending: 0,
    atRunLimit: false,
    metWhileHeld: false,
    ...over,
  };
}

const tally = { on: 0, paused: 0, off: 0, pending: 0, metWhileHeld: 0 };

function list(rows: AutomationTriggerRowDto[], over: Partial<AutomationTriggerListDto> = {}): AutomationTriggerListDto {
  return { rows, projects: [{ projectId: 1, projectName: "Alice's site", tally }], tally, ...over };
}

function draw(answer: AutomationTriggerListDto) {
  act(() => {
    root.render(
      createElement(RefNavProvider, {
        value: {
          openTriggers: (project: number | null) => {
            opened.push(project);
          },
        },
        children: createElement(RailTriggersOf, { projectId: 1, list: answer, now: NOW }),
      }),
    );
  });
}

const rows = () => [...container.querySelectorAll(".railtrig__row")];
const lineOf = (el: Element, part: string) => el.querySelector(`.railtrig__${part}`)?.textContent ?? "";
const buttons = () => [...container.querySelectorAll("button")];
const button = (label: string) => buttons().find((one) => one.textContent === label);

beforeEach(() => {
  hoisted.wrote = [];
  opened = [];
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("the project sidebar's triggers", () => {
  it("lists each trigger switched on with what comes next, and counts those switched off", () => {
    draw(list([
      row(),
      row(
        { startsOnTime: false, held: { kind: "not_yet", nextAt: at(13, 33) }, conditionRoleName: "Proofreader" },
        { id: 12, name: "File the proofreading", when: { kind: "tasks" }, nextAt: at(13, 33), condition: { filter: "", below: 1, roleId: 3 } },
      ),
      row(
        { startsOnTime: false, held: { kind: "pending_left" }, pending: 1, atRunLimit: true, runLimit: 1 },
        { id: 13, name: "Wordsmith", when: { kind: "idle" } },
      ),
      row({ held: { kind: "disabled" } }, { id: 14, name: "Switched off", enabled: false }),
    ]));

    const [every, tasks, idle, ...rest] = rows();
    expect(rest).toEqual([]);
    expect(lineOf(every, "name")).toBe("File the article work");
    expect(lineOf(every, "where")).toBe(`Articles${t("auto.trig.sep")}${tf("auto.side.every", { minutes: 30 })}`);
    expect(lineOf(every, "next")).toBe(
      tf("face.trig.next", { at: formatTimeOfDay(new Date(at(13, 32))), left: tf("auto.trig.inMinutes", { n: 1 }) }),
    );
    expect(every.querySelector(".railtrig__next--accent")).not.toBeNull();

    expect(lineOf(tasks, "where")).toContain("Proofreader");
    expect(lineOf(tasks, "next")).toBe(tf("face.trig.check", { at: formatTimeOfDay(new Date(at(13, 33))) }));
    expect(tasks.querySelector(".railtrig__next--muted")).not.toBeNull();

    // Starts waiting come before what holds it.
    expect(lineOf(idle, "where")).toBe(`Articles${t("auto.trig.sep")}${t("auto.trigger.whenIdle")}`);
    expect(lineOf(idle, "next")).toBe(`${tf("auto.trig.pending", { n: 1 })}${t("face.trig.atLimit")}`);
    expect(idle.querySelector(".railtrig__next--heed")).not.toBeNull();

    expect(container.querySelector(".railtrig__foot")?.textContent).toBe(
      `${tf("face.trig.off", { n: 1 })}${t("auto.trig.sep")}${t("face.trig.seeAll")}`,
    );
    act(() => button(t("face.trig.seeAll"))?.click());
    expect(opened).toEqual([1]);
  });

  it("says what holds a trigger back instead of when it starts", () => {
    draw(list([
      row({ held: { kind: "paused" } }),
      row({ held: { kind: "triggers_held", allProjects: true, until: null } }, { id: 12 }),
      row(
        { startsOnTime: false, held: { kind: "condition" } },
        { id: 13, when: { kind: "tasks" }, nextAt: at(12, 0), condition: { filter: "", below: 1 } },
      ),
    ]));
    const [paused, held, unmet] = rows();
    expect(lineOf(paused, "next")).toBe(t("auto.trig.paused"));
    expect(lineOf(held, "next")).toBe(tf("face.trig.held", { until: t("auto.trig.untilResumed") }));
    // A condition checked and not met says so, not the time it was checked at, which has passed.
    expect(lineOf(unmet, "next")).toBe(t("auto.trig.condition"));
  });

  it("names a trigger with no name by when it files a task", () => {
    draw(list([row({}, { name: "  " })]));
    expect(lineOf(rows()[0], "name")).toBe(tf("auto.side.every", { minutes: 30 }));
  });

  it("holds this project's triggers for the span picked, and resumes them while held", async () => {
    draw(list([row()]));
    act(() => button(t("face.trig.holdThis"))?.click());
    expect(buttons().map((one) => one.textContent)).toContain(t("auto.trig.forToday"));
    await act(async () => button(t("auto.trig.forToday"))?.click());
    expect(hoisted.wrote).toEqual(["hold 1 today"]);

    draw(list([row({ held: { kind: "triggers_held", allProjects: false, until: null } })], {
      projects: [{ projectId: 1, projectName: "Alice's site", tally, hold: { projectId: 1, heldAt: at(13, 0) } }],
    }));
    expect(container.querySelector(".railtrig__held")?.textContent).toBe(
      tf("face.trig.held", { until: t("auto.trig.untilResumed") }),
    );
    await act(async () => button(t("auto.trig.resume"))?.click());
    expect(hoisted.wrote).toEqual(["hold 1 today", "resume 1"]);
  });

  it("draws nothing for a project with no trigger, unless its triggers are held", () => {
    draw(list([]));
    expect(container.querySelector(".railtrig")).toBeNull();

    draw(list([], { projects: [{ projectId: 1, projectName: "Alice's site", tally, hold: { projectId: 1, heldAt: at(13, 0) } }] }));
    expect(container.querySelector(".railtrig")).not.toBeNull();
    expect(button(t("auto.trig.resume"))).toBeDefined();
  });
});
