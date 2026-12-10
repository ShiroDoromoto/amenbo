// @vitest-environment jsdom
// The "triggers" tab (`AMB-D-1275`). Only the writes are stubbed; the list is handed in as core would
// answer it, and the table, the line over it and the hold press all run for real.
//
// What these guard: **every trigger is a row under its project's heading**, its name, its automation
// and role, its condition, when it next starts, what holds it back and its switch; **the time is told
// only for a trigger that starts on time** (`AMB-D-1276`), and one decided by a script says when it is
// checked and who decides; **the state column says the first thing that holds a trigger back**, in the
// colour it is read in — starts waiting before a failure, a failure before what core says; **the line
// over the table counts them** and leaves out what is zero; **the switch switches and opens nothing**,
// while the row opens; and **"hold all" offers the three spans and turns into "resume" while held**.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AutomationTriggerListDto, AutomationTriggerRowDto } from "../bindings/bindings";

const hoisted = vi.hoisted(() => ({
  /** Every write asked for, in order. */
  wrote: [] as string[],
}));

vi.mock("../core/automations", () => ({
  setAutomationTriggerEnabled: async (id: number, on: boolean) => {
    hoisted.wrote.push(`switch ${id} ${on}`);
  },
  holdTriggers: async (project: number | null, span: string) => {
    hoisted.wrote.push(`hold ${project} ${span}`);
  },
  resumeTriggers: async (project: number | null) => {
    hoisted.wrote.push(`resume ${project}`);
  },
}));

import { errText, formatDayTime, t, tf } from "../core/i18n";
import { formatTimeOfDay } from "../core/i18n/format";
import { TriggersTab } from "./TriggersTab";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
let opened: number[];

/** The clock the tab reads: 13:31 on the reader's own day. */
const NOW = new Date(2026, 11, 9, 13, 31);
const at = (hours: number, minutes: number, day = 9) => new Date(2026, 11, day, hours, minutes).toISOString();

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
  const projects = [...new Map(rows.map((one) => [one.projectId, one.projectName])).entries()].map(
    ([projectId, projectName]) => ({ projectId, projectName, tally }),
  );
  return { rows, projects, tally: { ...tally, on: rows.filter((one) => one.trigger.enabled).length }, ...over };
}

async function render(shown: AutomationTriggerListDto, projectId: number | null = null) {
  await act(async () => {
    root.render(createElement(TriggersTab, { projectId, list: shown, onOpen: (one: AutomationTriggerRowDto) => opened.push(one.trigger.id) }));
  });
}

const cells = (n: number) => [...container.querySelectorAll(".trigtab__row")][n]!.querySelectorAll("td");

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(NOW);
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  hoisted.wrote = [];
  opened = [];
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.useRealTimers();
});

describe("the triggers tab", () => {
  it("draws each trigger under its project's heading, its name, automation, role and condition", async () => {
    await render(
      list([
        row(),
        row(
          { projectId: 2, projectName: "Bob's blog", automationName: "Dev loop", roleName: undefined, startsOnTime: false },
          { id: 12, name: "", when: { kind: "idle" } },
        ),
      ]),
    );
    expect([...container.querySelectorAll(".trigtab__project")].map((one) => one.textContent)).toEqual([
      "Alice's site",
      "Bob's blog",
    ]);
    expect(cells(0)[0].textContent).toBe("File the article work");
    expect(cells(0)[1].textContent).toBe(`Articles${tf("auto.trig.toRole", { role: "Writer" })}`);
    expect(cells(0)[2].textContent).toBe(tf("auto.side.every", { minutes: 30 }));
    // One with no name is named by its condition, and one with no role says none.
    expect(cells(1)[0].textContent).toBe(t("auto.trigger.whenIdle"));
    expect(cells(1)[1].textContent).toBe("Dev loop");
  });

  it("says a script and a condition in the condition column", async () => {
    await render(
      list([
        row({ startsOnTime: false }, {
          when: { kind: "every", minutes: 1440 },
          script: { program: "check.sh", args: [], timeoutMinutes: 10 },
        }),
        row({ startsOnTime: false }, {
          id: 12,
          when: { kind: "tasks" },
          condition: { filter: "", below: 3 },
        }),
      ]),
    );
    expect(cells(0)[2].textContent).toBe(
      `${tf("auto.side.everyDays", { days: 1 })}${t("auto.trig.sep")}${t("auto.trig.script")}`,
    );
    expect(cells(1)[2].textContent).toBe(tf("auto.trig.below", { below: 3 }));
  });

  it("tells the time only of a trigger that starts on time, and when the others are checked", async () => {
    await render(
      list([
        row(),
        row(
          { startsOnTime: false, held: { kind: "not_yet", nextAt: at(9, 0, 10) } },
          { id: 12, when: { kind: "every", minutes: 1440 }, script: { program: "check.sh", args: [], timeoutMinutes: 10 }, nextAt: at(9, 0, 10) },
        ),
        row({ startsOnTime: false, held: undefined, pending: 1 }, { id: 13, when: { kind: "idle" } }),
      ]),
    );
    expect(cells(0)[3].textContent).toBe(`${formatTimeOfDay(new Date(at(13, 32)))}${tf("auto.trig.inMinutes", { n: 1 })}`);
    expect(cells(0)[3].className).toBe("trigtab__accent");
    expect(cells(1)[3].textContent).toBe(
      `${tf("auto.trig.checkAt", { at: formatDayTime(new Date(at(9, 0, 10))) })}${t("auto.trig.byScript")}`,
    );
    expect(cells(2)[3].textContent).toBe("—");
  });

  it("says the first thing that holds a trigger back, in its colour", async () => {
    const refused = {
      at: at(16, 15, 6),
      code: "error",
      message_en: "the script exited with code 1",
      fields: {},
      parts: [],
    };
    await render(
      list([
        row({ pending: 1, atRunLimit: true, runLimit: 2, held: { kind: "pending_left" } }, { lastRefused: refused }),
        row({ held: { kind: "disabled" } }, { id: 12, enabled: false, lastRefused: refused }),
        row({ held: { kind: "paused" } }, { id: 13 }),
        row({ held: { kind: "triggers_held", allProjects: true, until: null }, metWhileHeld: true }, { id: 14 }),
        row({ held: { kind: "no_room", underWay: 2, max: 2 } }, { id: 15 }),
        row({}, { id: 16 }),
      ]),
    );
    expect(cells(0)[4].className).toBe("trigtab__heed");
    expect(cells(0)[4].textContent).toBe(`${tf("auto.trig.pending", { n: 1 })}${tf("auto.trig.atLimit", { n: 2 })}`);
    expect(cells(1)[4].className).toBe("trigtab__stop");
    expect(cells(1)[4].textContent).toBe(
      `${t("auto.trig.refused")}${formatDayTime(new Date(refused.at))} ${errText(refused)}`,
    );
    expect(cells(2)[4].textContent).toBe(`${t("auto.trig.paused")}${t("auto.trig.pausedWhy")}`);
    expect(cells(3)[4].textContent).toBe(
      `${t("auto.trig.held")}${t("auto.pick.every")}${t("auto.trig.sep")}${t("auto.trig.untilResumed")}${t("auto.trig.sep")}${t("auto.trig.metWhileHeld")}`,
    );
    expect(cells(4)[4].textContent).toBe(`${t("auto.trig.noRoom")}${tf("auto.trig.noRoomWhy", { n: 2, max: 2 })}`);
    expect(cells(5)[4].textContent).toBe(t("auto.trig.waitTime"));
  });

  it("draws the end of what a script printed under the failure, and none where it printed nothing", async () => {
    const refused = { at: at(16, 15, 6), code: "error", message_en: "no answer", fields: { output_tail: "one\nnot logged in" }, parts: [] };
    const said = `${t("auto.trig.refused")}${formatDayTime(new Date(refused.at))} ${errText(refused)}`;
    const met = `${t("auto.trig.sep")}${t("auto.trig.metWhileHeld")}`;
    await render(
      list([
        row({ metWhileHeld: true }, { lastRefused: refused }),
        row({}, { id: 12, lastRefused: { ...refused, fields: {} } }),
      ]),
    );
    const tail = cells(0)[4].querySelector("pre")!;
    expect(tail.textContent).toBe("one\nnot logged in");
    expect(cells(0)[4].textContent).toBe(`${said}${met}one\nnot logged in`);
    expect(cells(1)[4].querySelector("pre")).toBeNull();
    expect(cells(1)[4].textContent).toBe(said);
    // A press on the output is for reading it, and opens nothing.
    await act(async () => tail.click());
    expect(opened).toEqual([]);
  });

  it("opens the output scrolled to its end", async () => {
    const height = vi.spyOn(Element.prototype, "scrollHeight", "get").mockReturnValue(500);
    try {
      const refused = { at: at(16, 15, 6), code: "error", message_en: "no answer", fields: { output_tail: "one\ntwo" }, parts: [] };
      await render(list([row({}, { lastRefused: refused })]));
      expect(cells(0)[4].querySelector("pre")!.scrollTop).toBe(500);
    } finally {
      height.mockRestore();
    }
  });

  it("counts them on the line over the table, leaving out what is zero", async () => {
    await render(
      list([row()], { tally: { on: 4, paused: 1, off: 1, nextStartAt: at(13, 32), pending: 1, metWhileHeld: 0 } }),
    );
    expect(container.querySelector(".trigtab__sum")?.textContent).toBe(
      [
        tf("auto.trig.sumOn", { n: 4 }) + tf("auto.trig.sumPaused", { n: 1 }),
        tf("auto.trig.sumNext", { at: formatTimeOfDay(new Date(at(13, 32))) }),
        tf("auto.trig.pending", { n: 1 }),
      ].join(t("auto.trig.sep")),
    );
    await render(list([row()], { tally: { ...tally, on: 1 } }));
    expect(container.querySelector(".trigtab__sum")?.textContent).toBe(tf("auto.trig.sumOn", { n: 1 }));
  });

  it("says until when the triggers are held, and how many start once resumed", async () => {
    await render(
      list([row()], {
        allProjectsHold: { heldAt: at(12, 0), until: at(14, 0) },
        tally: { ...tally, on: 1, metWhileHeld: 2 },
      }),
    );
    expect(container.querySelector(".trigtab__sum")?.textContent).toBe(
      [
        tf("auto.trig.sumOn", { n: 1 }),
        tf("auto.trig.sumHeld", { until: tf("auto.trig.until", { at: formatTimeOfDay(new Date(at(14, 0))) }) }),
        tf("auto.trig.sumMet", { n: 2 }),
      ].join(t("auto.trig.sep")),
    );
  });

  it("switches a trigger from its switch without opening it, and opens it from the row", async () => {
    await render(list([row()]));
    await act(async () => { container.querySelector<HTMLInputElement>(".trigtab__switch input")!.click(); });
    expect(hoisted.wrote).toEqual(["switch 11 false"]);
    expect(opened).toEqual([]);
    await act(async () => { container.querySelector<HTMLTableRowElement>(".trigtab__row")!.click(); });
    expect(opened).toEqual([11]);
  });

  it("holds every project's triggers for the span picked, and resumes them while held", async () => {
    await render(list([row()]), 1);
    const press = () => container.querySelector<HTMLButtonElement>(".trighold")!;
    expect(press().textContent).toBe(t("auto.trig.holdAll"));
    await act(async () => { press().click(); });
    expect([...container.querySelectorAll(".trighold__one")].map((one) => one.textContent)).toEqual([
      t("auto.trig.forHour"),
      t("auto.trig.forToday"),
      t("auto.trig.untilIResume"),
    ]);
    await act(async () => { container.querySelectorAll<HTMLButtonElement>(".trighold__one")[0]!.click(); });
    expect(hoisted.wrote).toEqual(["hold null hour"]);

    await render(list([row()], { allProjectsHold: { heldAt: at(12, 0) } }), 1);
    expect(press().textContent).toBe(t("auto.trig.resume"));
    await act(async () => { press().click(); });
    expect(hoisted.wrote).toEqual(["hold null hour", "resume null"]);
  });

  it("says there are none where none is listed", async () => {
    await render(list([]));
    expect(container.querySelector(".trigtab")).toBeNull();
    expect(container.querySelector(".auto__empty")?.textContent).toBe(t("auto.trig.empty"));
  });
});
