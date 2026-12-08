// **A launch's pane, shown by its roles.**
//
// An automation is split into roles, each with a headcount: so many seats, each taking the tasks
// under that role one at a time (`AMB-D-1123`). One launch is one pane, and what a reader watching it
// wants to know is which role is doing what, and what is waiting for it. So the pane's body draws the
// roles.
//
// **A role with a task is a desk**: one with a run in a seat, a task waiting for it to take, or a task
// of it stopped until the task its round's failure was filed as closes.
// The desks stand in rows from the top left, in the order they came, as many to a row as the pane's
// width holds, none narrower than 300px; a row that is full goes on in the next. The desks of one row
// are all as tall as its tallest, so a short desk's spare height is room inside it, not a gap beside
// it. The pane keeps that order as one list of its own, with no time written down: a desk that comes is
// put at its end — several at once, in the order their roles are defined in — and a desk whose role
// runs out of tasks is taken out, the desks after it each moving up one place. So a desk that comes
// moves no other, and a desk moves only for one before it going. What a desk or its seats are doing
// never moves it. A pane opened, or brought back when the app starts again, begins in the order the
// roles are defined in; one whose project was left and is come back to, or turned back from its
// terminal, stands its desks as they stood, those gone meanwhile taken out and those come put at the
// end (`./deskOrders`). A change in the pane's width changes how many stand in a row, never the order.
// A desk moving to its new place slides there, one coming fades in and one going fades out, but none
// for a reader who asks for less motion. Only the room the desks are in scrolls; the pane's own place on
// the page stays.
//
// **A desk's head is one line, never wrapped**: the role's icon and name, "stops after the task" where
// the role is held on its own, how many seats are at work out of its headcount, a small square per seat,
// and the role's "⋯". The whole launch's pause puts no chip on the desks: the launch's head and the seats
// say it. The count is never cut, as it is what tells how many are at work; where the line is short of
// room the chip gives way first, down to an ellipsis; the head stays inside the desk, its squares and
// "⋯" with it.
//
// **The "⋯" opens the role's menu**, hung under its right end and free to stand past the pane's edge.
// One menu is open at a time: pressing another "⋯" closes the one before, pressing the same one again
// closes it, and so does a press outside it or Escape, which puts the reader back on the "⋯". In it,
// under the role's icon and name:
//
// - **The headcount for this launch alone** (`AMB-D-1123`), stepped or typed between 1 and the cap
//   (`AMB-D-1124`), beside the default headcount — the definition's — and a line on what a change does.
//   Stepping and typing only change the box; the launch takes the number when "Apply" beside it is
//   pressed, and not before (`AMB-D-1189`): a launch's seats move the moment its headcount does, so a
//   number on its way to the one meant must not reach it. While the box differs from the launch's
//   headcount, a line says what it goes from and to; while the press is on its way, the button says so.
//   "Apply" cannot be pressed on a number out of the bounds, nor where the box is the launch's own. A
//   raise is taken up at once; a cut lets seats go as their tasks end; the launch goes back to the
//   default when it ends. Where the launch's headcount and the default differ, a link puts it back to
//   the default, the box with it. Applying leaves the menu open.
// - **"Stop after the task"**, or "Resume" where the role is stopped — the role's own stop, apart from
//   the whole launch's pause (`AMB-D-1019`). Pressed, the menu closes. While the whole launch is paused
//   it cannot be pressed, and its line says why.
//
// There is no "⋯" where there is nothing for it to work on: on a run kept from before launches, and on
// a launch that has ended.
//
// **Under the head, a line in the heed colour, only where a cut is still letting seats go** — how many
// are at work, the headcount they come down to and how many seats are still to go. It is not said while
// the role is stopped. That this launch has a headcount other than the default is said in the role's
// menu alone, beside the default: "2 / 3 working" already says how many there are.
//
// **Beside it, quietly, a line where the role waits for the run limit** (`AMB-D-1145`): a task waits for
// it and a seat of it is free, but the launch has as many runs under way as the limit lets go at once.
// One line with the limit, not a list of who waits; the limit is changed in the launch's own menu
// (`./LaunchHead`).
//
// A seat whose round failed, is paused or waits holds its place but is not counted as at work, and its
// square is not filled as one at work.
//
// **Under the head, a row per seat at work** (`AMB-D-1141`): the task and how long its round has run, in
// whole minutes, and under them the run's number and the step it is on. The run's number and step are
// said here and nowhere over the pane: no one run stands for a launch.
// A seat on a step that may wait for a person is in the person's colour, its border, its band and a
// chip saying so where the time would be; a desk with such a seat has its border in that colour too.
// A paused seat says it has stopped, where the time would be, and one asked to pause once the action
// under way ends says it is pausing. A seat whose round passed a task on to
// another role says "→ role" under its step. Where the role is held — by itself, or the whole launch
// paused — each seat at work says it stops after this task. **A free seat has no row**: the squares in
// the head say how many there are. **The tasks waiting** for the role are counted under the seats, with
// the first of them — the one the role takes next — by reference and title, and the rest as "and N more";
// one passed on from another role says which. A role started by a trigger counts its pending starts
// instead, the first by the trigger that wrote it and the title it hands on — where a seat of it is at
// work; one with nothing else on it is on the bar (below). **The
// tasks stopped** until the task their round's failure was filed as closes are counted under those, each
// by reference and title, and the desk's border is in the stop colour.
//
// **A role's tasks that move only once a person has done something** — a value still open before
// theirs, or a decision not settled (`AMB-D-1144`, `AMB-D-1155`) — are one line under the rest, "Tasks
// waiting for a person: 3", only how many and nothing to press — a person looks for them in the list of
// tasks. A task waiting for another task or for its start goes on by itself, and one still being
// created is in the hands of whoever is creating it; neither is said. They are counted again when the
// store changes, not on each look for a task.
//
// **A role with no task is on the bar under the desks**, one line each, wrapping: its icon, its name, its
// headcount and, where there are any, its tasks waiting for a person. A role whose only work is pending
// starts its triggers wrote is on the bar too — unless it is stopped once its task is done, which keeps
// the desk its menu is on — with how many after its headcount — "Pending starts 1" —
// and a role a trigger starts on time says when it next does — "Trigger next 13:32", the day in place
// of the time where it is not today, both in full on hover (`AMB-D-1275`). Only a trigger switched on
// and held back by nothing but its time says so (`AMB-D-1276`); the list of the triggers is read again
// when that time goes by (`../core/automations`). The bar is in the room the desks scroll in, so
// however many it holds, it never takes the desks' height.
//
// **A seat is pressed to turn this same pane to its terminal.** The terminal has a bar over it: the way
// back to the roles, and whose round it is — the role, the seat, the task, the step and how long it has
// run. It names no other seat: the way to another seat's terminal is back to the roles and that seat
// pressed. Where a step that may wait for a person turned the pane, the bar says so in one line.
//
// **What has already happened is not drawn** (`AMB-D-1141`): a failure filed as a task is said, while its
// task waits, under the launch's header (`./LaunchHead`), and the rest is read on the history.
//
// **A round that needs a person, out of sight in the room, is named at the room's edge**: one that may
// wait for a person, one that failed, and one whose terminal has been quiet into the second stage. What
// is read is the mark that says so on the seat, not the seat: a seat partly in sight whose mark is cut
// off counts. Where such a mark is above what the room shows, a notice at its top says what is there
// and how many — "↑ Waiting for input 1" — and one at its bottom says what is below. Pressing it
// scrolls the room to the nearest of them; nothing scrolls by itself. The notices are read again only
// when the room scrolls or changes size, so a notice does not come and go under the reader's eye.
//
// **A round whose terminal has gone quiet is marked, in two stages**, and only by what was measured:
// how long it has been since anything came out of its terminal (`../talk/moving`). Every seat at work
// is measured, in sight or not: the seat in front by the terminal the pane draws, the rest by what Rust
// holds of their terminals (`../talk/runOutputs`), read only while such a seat is at work. Past five
// minutes the seat says so — "no output 12 min" in place of its time — and takes the heed colour, its
// desk's border with it; past twice the time its own step is expected to take, it takes the stop
// colour. Nothing is done about it — no round is stopped or turned for a silence (`AMB-D-748`). A
// paused or failed round is not measured.
//
// **The only thing that moves is a small dot on a seat at work**: it fades in and out, slowly, so the
// eye finds which seat is working without the pane moving at the edge of sight all day. A seat that
// waits for a person, is paused, failed or quiet says so in words and stays still. Where the reader
// asks for less motion the dot stays lit and does not fade.
//
// **A run kept from before launches were** sits in no seat: it is drawn as one desk of the role its
// round is under — or of the automation's one role, where the round wrote none down and the automation
// has only one; or of the automation, where it has more — with that run its one seat, and every other
// role of the automation on the bar.
//
// The role's name and icon are the definition's as it is now (`AMB-D-1015`) — the launch's, read with
// it, or the project's roles (`../core/projectRoles`) for a run kept from before launches. The icon is
// drawn from its seed (`AMB-D-686`).
import { Fragment, memo, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode, type RefObject } from "react";
import { useProjectRoles } from "../core/projectRoles";
import {
  holdLaunchRole,
  nextStartsByRole,
  releaseLaunchRole,
  resetLaunchHeadcount,
  setLaunchHeadcount,
  useLaunchState,
  useTriggerList,
  useTriggerTurn,
} from "../core/automations";
import { errText, t, tf } from "../core/i18n";
import { pushNotice } from "../core/notice";
import { formatNumber, nextAtLabel, nextAtShort } from "../core/i18n/format";
import { switchesTo } from "../core/runVersion";
import { Icon } from "../components/Icon";
import { Menu, MenuItem } from "../components/Menu";
import { StepBadge, type StepBy } from "../components/StepBadge";
import { Stepper } from "../components/Stepper";
import { RoleIcon } from "../screens/AutomationRoles";
import { clockOf, type Say } from "../talk/nameplate";
import { quietAt, type Quiet } from "../talk/moving";
import { runFrameId } from "../talk/layout";
import { useRunOutputs } from "../talk/runOutputs";
import { deskOrderOf, keepDeskOrder } from "./deskOrders";
import type { AutomationAwaitsPersonDto, AutomationLaunchStateDto, AutomationRunCardDto, TaskRoleDto } from "../bindings/bindings";

/** How the run in a seat stands, as its row says it. */
export type SeatState =
  /** Under way. */
  | "running"
  /** Under way on a step that may stop and wait for a person (`AutomationRunCardDto.interactive`).
   *  Whether it is waiting is not something the app reads (`AMB-D-858`); the step's own flag is what
   *  it goes by. */
  | "asks"
  /** Before a built-in that waits for something, or an action that takes one run at a time. */
  | "waiting"
  /** Held by a pause. */
  | "paused"
  /** The run failed. */
  | "failed";

/** One seat at work, as its row says it. */
export type Seat = {
  readonly run: number;
  /** The task, as its reference and title; null before the round has taken one. */
  readonly task: string | null;
  /** The step it is on; null before the first has opened. */
  readonly step: string | null;
  /** Who carries that step out, as its badge says it (`../components/StepBadge`); null where nothing
   *  says so yet. */
  readonly by: StepBy | null;
  /** That step's agent is run in a clean room (`AMB-D-1227`). */
  readonly cleanRoom: boolean;
  readonly state: SeatState;
  /** When its round began, in milliseconds since the epoch; null where nothing is written. */
  readonly since: number | null;
  /** The roles its round passed a task on to, by name. */
  readonly to: readonly string[];
  /** Asked to pause once the action under way ends, and still on it (`AutomationRunCardDto.pauseRequested`). */
  readonly pausing: boolean;
  /** The saved version its run moves to as it starts its next round, where a newer one than its own is
   *  saved (`AMB-D-1236`); null where it goes on with its own. */
  readonly next: number | null;
};

/** One task, or one pending start of a role started by a trigger, waiting for a role to take it. */
export type Waiting = {
  /** What tells it from the others: the task's id, or the pending start's. */
  readonly key: string;
  /** The task's reference, or the name of the trigger that wrote the pending start. */
  readonly ref: string;
  /** Its title — blank for a pending start that hands on none. */
  readonly title: string;
  /** The role it was passed on from, by name; null where none passed it on. */
  readonly from: string | null;
};

/** One task stopped until the task its round's failure was filed as closes. */
export type Stopped = {
  readonly ref: string;
  readonly title: string;
};

/** What a role's menu works on: the launch's own numbers for the role. */
export type DeskControl = {
  readonly launch: number;
  /** The default headcount — the definition's — which the launch goes back to when it ends. */
  readonly defined: number;
  /** How many of its seats are working a task, which a cut waits on. */
  readonly underWay: number;
  /** How many seats a cut has still to let go as their tasks end. */
  readonly toLetGo: number;
  /** Whether the role is stopped on its own, apart from the whole launch's pause. */
  readonly held: boolean;
  /** Whether the whole launch is paused, which leaves the role's own stop out of reach. */
  readonly paused: boolean;
  /** The most one role may have (`AMB-D-1124`). */
  readonly max: number;
};

/** One role with a task: its seats at work, the tasks waiting for it and its tasks stopped. */
export type Desk = {
  /** The role's id, or null for a round under no role. */
  readonly role: number | null;
  /** Where the role stands among its automation's roles as they are defined, counting those with no
   *  task, from 0: the order the desks of a pane just opened stand in, and that of desks coming at once. */
  readonly order: number;
  readonly name: string;
  /** The role's icon seed; null for none written, where it is drawn from its name. */
  readonly icon: string | null;
  readonly headcount: number;
  /** Whether it takes no new task — held itself, or the whole launch paused. */
  readonly held: boolean;
  /** Whether it is held on its own, which its head says; the whole launch's pause is said in the
   *  launch's head and on the seats, not on every desk. */
  readonly heldAlone: boolean;
  readonly seats: readonly Seat[];
  /** How many tasks are waiting for it, and the first of them — the one it takes next. */
  readonly waiting: number;
  readonly first: readonly Waiting[];
  /** Its tasks stopped until the task their round's failure was filed as closes. */
  readonly stopped: readonly Stopped[];
  /** Its tasks waiting for a person's hand (`AMB-D-1144`); null where none is. */
  readonly awaits: AutomationAwaitsPersonDto | null;
  /** **The run limit it waits for** (`AMB-D-1145`): a task waits for it and a seat of it is free, but the
   *  launch has as many runs under way as the limit lets go at once. Null where it does not wait for it. */
  readonly atLimit: number | null;
  /** What its menu works on; null where there is nothing to work on — a run kept from before launches,
   *  or a launch that has ended. */
  readonly control: DeskControl | null;
};

/** One role with no task, on the bar under the desks. */
export type IdleRole = {
  readonly role: number;
  readonly name: string;
  readonly icon: string | null;
  /** Its headcount; null for a run kept from before launches, which holds none. */
  readonly headcount: number | null;
  /** Its tasks waiting for a person's hand (`AMB-D-1144`); null where none is, and on a run kept from
   *  before launches, which reads none. */
  readonly awaits: AutomationAwaitsPersonDto | null;
  /** How many pending starts its triggers wrote wait to be taken (`AMB-D-1259`) — 0 where none does. */
  readonly pending: number;
};

/** How the run in a seat stands: off its row, and off the pane's own run where it is that one — null
 *  on a launch's pane with no seat in front yet. */
export function seatStateOf(seat: AutomationRunCardDto, front: Say | null): SeatState {
  if (seat.status === "failed") return "failed";
  if (seat.status === "paused") return "paused";
  if (seat.waiting || seat.waitsForRoom) return "waiting";
  return seat.interactive === true || (front !== null && seat.run === front.run && front.interactive) ? "asks" : "running";
}

/** When the round in a seat began, in milliseconds since the epoch, or null where nothing is written. */
function seatSince(seat: AutomationRunCardDto): number | null {
  const at = Date.parse(seat.roleStartedAt ?? seat.startedAt ?? "");
  return Number.isNaN(at) ? null : at;
}

/**
 * **The desks of the launch `launch` and the roles on the bar**, each in the order the roles are
 * defined in, with `front` the pane's own run — null where the launch has no seat in front yet, waiting
 * for a task to take. A role is a desk where a run is in one of its seats, a task is waiting for it, or a
 * task of it is stopped (`AutomationLaunchStateDto.attention`). One whose only work is pending starts
 * waiting is on the bar, counting them, unless it is stopped once its task is done.
 */
export function desksOf(launch: AutomationLaunchStateDto, front: Say | null): { desks: Desk[]; idle: IdleRole[] } {
  const names = new Map(launch.roles.map((role) => [role.role, role.name]));
  const nameOf = (role: number | undefined) => (role === undefined ? undefined : names.get(role));
  const desks: Desk[] = [];
  const idle: IdleRole[] = [];
  for (const [order, role] of launch.roles.entries()) {
    const awaits = role.awaitsPerson ?? null;
    const stopped = launch.attention.flatMap((one) =>
      one.kind === "stopped" && one.role === role.role && one.taskRef !== undefined
        ? [{ ref: one.taskRef, title: one.title ?? "" }]
        : []);
    // A role stopped once its task is done stays a desk: its menu is where it is let go again.
    const startsAlone = !role.held && role.firstWaiting.length > 0 && role.firstWaiting.every((work) => work.pendingStart !== undefined);
    if (role.runs.length === 0 && stopped.length === 0 && (role.waiting === 0 || startsAlone)) {
      idle.push({ role: role.role, name: role.name, icon: role.icon ?? null, headcount: role.headcount, awaits, pending: role.waiting });
      continue;
    }
    desks.push({
      role: role.role,
      order,
      name: role.name,
      icon: role.icon ?? null,
      headcount: role.headcount,
      held: role.held || launch.status === "paused",
      heldAlone: role.held,
      seats: role.runs.map((seat) => ({
        run: seat.run,
        task: seat.task === undefined ? null : `${seat.task.ref} ${seat.task.title}`,
        step: seat.stepName ?? null,
        by: seat.stepBy ?? null,
        cleanRoom: seat.cleanRoom === true,
        state: seatStateOf(seat, front),
        since: seatSince(seat),
        pausing: seat.status === "running" && seat.pauseRequested,
        next: switchesTo(seat.version, launch.version) ?? null,
        to: [...new Set(seat.passes.flatMap((pass) => {
          const to = pass.current === true ? nameOf(pass.toRole) : undefined;
          return to === undefined ? [] : [to];
        }))],
      })),
      waiting: role.waiting,
      first: role.firstWaiting.slice(0, 1).map((work) => ({
        key: work.task === undefined ? `start-${work.pendingStart}` : `task-${work.task}`,
        ref: work.taskRef ?? work.trigger ?? "",
        title: work.title,
        from: nameOf(work.fromRole) ?? null,
      })),
      stopped,
      awaits,
      atLimit: role.atRunLimit ? launch.runLimit ?? null : null,
      control: launch.status === "ended" ? null : {
        launch: launch.launch,
        defined: role.defined,
        underWay: role.underWay,
        toLetGo: role.toLetGo,
        held: role.held,
        paused: launch.status === "paused",
        max: launch.maxHeadcount,
      },
    });
  }
  return { desks, idle };
}

/**
 * **The desk of a run kept from before launches**, and its automation's other roles on the bar, from
 * the run `run` and the project's roles `roles`. Its one seat is the run itself.
 *
 * A run over has no round going, and nor does one waiting for its next task: what it still carries is
 * the round it closed before.
 */
export function runDesks(run: Say, roles: readonly TaskRoleDto[]): { desks: Desk[]; idle: IdleRole[] } {
  const status = run.state?.status ?? "running";
  const going = status !== "completed" && status !== "canceled" && run.state?.waiting !== true;
  const own = roles.filter((role) => role.automationId === run.automationId);
  // A round that wrote no role down is still under its automation's one role, where it has only one.
  const at = going ? run.round?.role ?? (own.length === 1 ? own[0]!.id : null) : null;
  const seat: Seat = {
    run: run.run,
    task: run.task === null ? null : `${run.task.ref} ${run.task.title}`,
    step: run.step === "" ? null : run.step,
    by: run.stepBy,
    cleanRoom: run.cleanRoom,
    state: status === "failed" ? "failed" : status === "paused" ? "paused" : run.interactive ? "asks" : "running",
    since: run.round?.startedAt ?? null,
    to: [],
    pausing: status === "running" && run.state?.pauseRequested === true,
    next: null,
  };
  const deskOf = (role: number | null, order: number, name: string, icon: string | null): Desk => ({
    role, order, name, icon, headcount: 1, held: false, heldAlone: false, seats: [seat], waiting: 0, first: [], stopped: [], awaits: null,
    atLimit: null, control: null,
  });
  const idleOf = (role: TaskRoleDto): IdleRole => ({ role: role.id, name: role.name, icon: role.icon, headcount: null, awaits: null, pending: 0 });
  if (at === null) {
    // A pane no step has arrived in, on a run that has not read back yet, has no round to draw.
    const drawn = going && (run.round !== undefined || run.step !== "");
    return { desks: drawn ? [deskOf(null, 0, run.automation, null)] : [], idle: own.map(idleOf) };
  }
  return {
    desks: own.flatMap((role, order) => (role.id === at ? [deskOf(role.id, order, role.name, role.icon)] : [])),
    idle: own.filter((role) => role.id !== at).map(idleOf),
  };
}

/** The clock, read again each second while `ticking`. */
function useNow(ticking: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!ticking) return;
    setNow(Date.now());
    const tick = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(tick);
  }, [ticking]);
  return now;
}

/** Whether a seat standing at `state` is under way, and so has a time counted and a silence measured. */
function underWay(state: SeatState): boolean {
  return state === "running" || state === "asks";
}

/** How a round's silence stands, as its seat draws it. */
export type Silence = {
  readonly stage: Quiet;
  /** How long the terminal has been quiet, in milliseconds, where `stage` is past 0. */
  readonly for: number | null;
};

/** No silence measured. */
const UNMEASURED: Silence = { stage: 0, for: null };

/**
 * **How the silence of a round standing at `state` stands at `now`**, for a terminal whose last output
 * was at `lastOutput` on a step expected to take `expectedMinutes`. A round not under way is not
 * measured: a pause or a failure is what it is, and a quiet terminal says nothing more about it.
 */
export function silenceOf(
  state: SeatState,
  lastOutput: number | null,
  now: number,
  expectedMinutes: number | null,
): Silence {
  if (!underWay(state)) return UNMEASURED;
  const stage = quietAt(lastOutput, now, expectedMinutes);
  return { stage, for: stage === 0 || lastOutput === null ? null : now - lastOutput };
}

/** What a round needs a person for, as the notice at the room's edge counts it. */
export type Attn = "asks" | "failed" | "stalled";

/** The order the notice names them in. */
const ATTNS: readonly Attn[] = ["asks", "failed", "stalled"];

/** What the notice calls each, with how many. */
const ATTN_KEY = {
  asks: "auto.run.roles.attn.asks",
  failed: "auto.run.roles.attn.failed",
  stalled: "auto.run.roles.attn.stalled",
} as const;

/**
 * **What a round standing at `state` needs a person for**, with its silence at `silence`: one that may
 * wait for a person, one that failed, or one quiet into the second stage. Null for the rest.
 */
export function attnOf(state: SeatState, silence: Silence): Attn | null {
  if (state === "asks") return "asks";
  if (state === "failed") return "failed";
  return silence.stage === 2 ? "stalled" : null;
}

/** How far past the room's edge a mark may stand and still be in sight: a box is measured in
 *  fractions of a pixel, and one drawn flush with the edge can come out a little past it. */
const SLACK = 1;

/** The room left between the room's edge and the mark scrolled to. */
const MARGIN = 8;

/** Where a mark stands — the chip that says a round needs a person — with `top` and `bottom` on the page. */
export type Mark = { readonly attn: Attn; readonly top: number; readonly bottom: number };

/**
 * **The marks out of sight above and below the room** that shows from `top` to `bottom` on the page,
 * each in the order they stand. A mark is out of sight as soon as any of it is past the room's edge: a
 * chip cut in half is not read.
 */
export function unseenOf(top: number, bottom: number, marks: readonly Mark[]): { up: Mark[]; down: Mark[] } {
  return {
    up: marks.filter((mark) => mark.top < top - SLACK),
    down: marks.filter((mark) => mark.bottom > bottom + SLACK),
  };
}

/**
 * **What a notice says for `attns`**: each kind with how many, in the order of `ATTNS`. Null where there
 * are none; `stop` where a failure or a stall is among them, which draws the notice in the stop colour.
 */
export function noticeOf(attns: readonly Attn[]): { what: string; stop: boolean } | null {
  if (attns.length === 0) return null;
  const parts = ATTNS.flatMap((attn) => {
    const n = attns.filter((one) => one === attn).length;
    return n === 0 ? [] : [tf(ATTN_KEY[attn], { n })];
  });
  return { what: parts.join(" ・ "), stop: attns.some((attn) => attn !== "asks") };
}

/** The marks in the room `at`, where they stand on the page, from the top down — not in the order they
 *  are written in, which goes along a row a desk at a time, every mark of one desk before the next's. */
function marksIn(at: HTMLElement): Mark[] {
  return [...at.querySelectorAll<HTMLElement>("[data-attn]")].map((el) => {
    const box = el.getBoundingClientRect();
    return { attn: el.dataset.attn as Attn, top: box.top, bottom: box.bottom };
  }).sort((a, b) => a.top - b.top);
}

/** The narrowest a desk is drawn, and the room between two desks side by side, in pixels. */
const DESK = 300;
const DESK_GAP = 12;

/**
 * **How many desks a row of a room `width` pixels wide inside holds**, none narrower than `DESK` with
 * `DESK_GAP` between them, and never fewer than one: a room narrower than a desk, or not laid out yet,
 * has one.
 */
export function columnsOf(width: number): number {
  return Math.max(1, Math.floor((width + DESK_GAP) / (DESK + DESK_GAP)));
}

/**
 * **The desks `desks` in the order the pane stands them in**, given the roles of the desks it stood
 * before, in their order — null where it has stood none yet, as on a pane just opened. The desks it
 * stood before keep their order, those gone are taken out and the ones after them move up, and those
 * come since are put at the end, in the order their roles are defined in. A pane that has stood none
 * stands them all in that order.
 */
export function deskOrder(before: readonly (number | null)[] | null, desks: readonly Desk[]): Desk[] {
  const byDefinition = (list: readonly Desk[]) => [...list].sort((a, b) => a.order - b.order);
  if (before === null) return byDefinition(desks);
  const kept = before.flatMap((role) => desks.filter((desk) => desk.role === role));
  return [...kept, ...byDefinition(desks.filter((desk) => !before.includes(desk.role)))];
}

/** How many desks a row of the room `room` holds, read again as it changes size. */
function useColumns(room: RefObject<HTMLDivElement | null>): number {
  const [columns, setColumns] = useState(1);
  useLayoutEffect(() => {
    const at = room.current;
    if (at === null) return;
    const measure = () => {
      const style = getComputedStyle(at);
      const pad = (parseFloat(style.paddingLeft) || 0) + (parseFloat(style.paddingRight) || 0);
      setColumns(columnsOf(at.clientWidth - pad));
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const watch = new ResizeObserver(measure);
    watch.observe(at);
    return () => watch.disconnect();
  }, [room]);
  return columns;
}

/** How long a desk takes to slide to its new place, and to fade in or out, in milliseconds. */
const DESK_MOVE = 450;
const DESK_FADE = 300;

/**
 * **The desks in the list `list` move to their places rather than jump**, measured after each draw: a
 * desk that stands at another place in the order than it did — the ones after a desk gone, moving up —
 * slides there from where it stood, one that came fades in and one gone fades out where it last stood.
 * A desk whose place in the order is the same but stands somewhere else — a desk before it grew or
 * shrank, the room narrowed by a scrollbar — is drawn there at once. The desks of the first draw with
 * any stand still, as do those of the first draw after the pane was out of sight, and all where the
 * reader asks for less motion or the page cannot animate.
 */
function useDeskMotion(list: RefObject<HTMLUListElement | null>): void {
  const was = useRef<Map<string, { el: HTMLElement; i: number; x: number; y: number; w: number; h: number }> | null>(null);
  useLayoutEffect(() => {
    const at = list.current;
    if (at === null) {
      // No desk is drawn: those that come next are a first draw again.
      was.current = null;
      return;
    }
    // A pane put out of sight lays nothing out, so no place read there is true: none is kept, and the
    // draw that shows the pane again is a first draw.
    const room = at.closest<HTMLElement>(".runroles__room");
    if (at.offsetParent === null || (room !== null && room.clientWidth === 0)) {
      was.current = null;
      return;
    }
    const before = was.current;
    const now = new Map<string, { el: HTMLElement; i: number; x: number; y: number; w: number; h: number }>();
    for (const el of at.querySelectorAll<HTMLElement>(":scope > .runroles__desk:not([data-leaving])")) {
      now.set(el.dataset.role ?? "run", {
        el, i: now.size, x: el.offsetLeft, y: el.offsetTop, w: el.offsetWidth, h: el.offsetHeight,
      });
    }
    was.current = now;
    const still = typeof window.matchMedia === "function" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (before === null || still || typeof at.animate !== "function") return;
    for (const [key, one] of now) {
      const old = before.get(key);
      if (old === undefined) {
        one.el.animate([{ opacity: 0 }, { opacity: 1 }], { duration: DESK_FADE, easing: "ease" });
      } else if (old.el === one.el && old.i !== one.i && (Math.abs(old.x - one.x) > 1 || Math.abs(old.y - one.y) > 1)) {
        one.el.animate(
          [{ transform: `translate(${old.x - one.x}px, ${old.y - one.y}px)` }, { transform: "none" }],
          { duration: DESK_MOVE, easing: "ease" },
        );
      }
    }
    // A desk gone is no longer React's: it is put back where it stood, out of the flow, as a picture
    // only — no mark of it counted, nothing in it pressed — and taken away once faded.
    for (const [key, old] of before) {
      if (now.has(key) || old.el.isConnected) continue;
      const ghost = old.el;
      ghost.setAttribute("data-leaving", "");
      ghost.setAttribute("aria-hidden", "true");
      ghost.inert = true;
      for (const mark of ghost.querySelectorAll("[data-attn]")) mark.removeAttribute("data-attn");
      Object.assign(ghost.style, {
        position: "absolute", left: `${old.x}px`, top: `${old.y}px`, width: `${old.w}px`, height: `${old.h}px`,
        pointerEvents: "none", margin: "0",
      });
      at.appendChild(ghost);
      const fade = ghost.animate([{ opacity: 1 }, { opacity: 0 }], { duration: DESK_FADE, easing: "ease", fill: "forwards" });
      fade.onfinish = () => ghost.remove();
    }
  });
}

/** What is out of sight above and below the room `room`, read again only as it scrolls or changes size. */
function useUnseen(room: RefObject<HTMLDivElement | null>): { up: Attn[]; down: Attn[] } {
  const [unseen, setUnseen] = useState<{ up: Attn[]; down: Attn[] }>({ up: [], down: [] });
  useLayoutEffect(() => {
    const at = room.current;
    if (at === null) return;
    const measure = () => {
      const box = at.getBoundingClientRect();
      // A room not laid out yet — a pane on a page not shown — has nothing out of sight.
      const { up, down } = unseenOf(box.top, box.bottom, box.height === 0 ? [] : marksIn(at));
      const next = { up: up.map((mark) => mark.attn), down: down.map((mark) => mark.attn) };
      setUnseen((before) =>
        before.up.join() === next.up.join() && before.down.join() === next.down.join() ? before : next,
      );
    };
    measure();
    at.addEventListener("scroll", measure, { passive: true });
    if (typeof ResizeObserver === "undefined") return () => at.removeEventListener("scroll", measure);
    const watch = new ResizeObserver(measure);
    watch.observe(at);
    return () => {
      at.removeEventListener("scroll", measure);
      watch.disconnect();
    };
  }, [room]);
  return unseen;
}

/** Scroll the room `at` until the nearest mark out of sight `up` or below it is wholly in sight. */
function scrollToUnseen(at: HTMLElement, up: boolean): void {
  const box = at.getBoundingClientRect();
  const unseen = unseenOf(box.top, box.bottom, marksIn(at));
  const mark = up ? unseen.up[unseen.up.length - 1] : unseen.down[0];
  if (mark === undefined) return;
  const by = up ? mark.top - box.top - MARGIN : mark.bottom - box.bottom + MARGIN;
  const still = typeof window.matchMedia === "function" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  at.scrollBy({ top: by, behavior: still ? "auto" : "smooth" });
}

/** The notice at the room's top or bottom edge, for the marks `attns` out of sight beyond it. */
function UnseenNotice({ attns, up, onPress }: { attns: readonly Attn[]; up: boolean; onPress: () => void }) {
  const notice = noticeOf(attns);
  if (notice === null) return null;
  return (
    <button
      type="button"
      className="runroles__unseen"
      data-edge={up ? "top" : "bottom"}
      data-stop={notice.stop || undefined}
      aria-label={tf(up ? "auto.run.roles.unseenUp" : "auto.run.roles.unseenDown", { what: notice.what })}
      onClick={onPress}
    >
      {up ? "↑" : "↓"} {notice.what}
    </button>
  );
}

/** The sentence `key` with its `{n}` drawn bold. */
function withBold(key: string, n: number): ReactNode {
  const [before, after = ""] = t(key).split("{n}");
  return (
    <>
      {before}
      <b>{n}</b>
      {after}
    </>
  );
}

/** What a seat says where its time would be, where its round is doing more than working. A seat of a
 *  held role that works no task — paused, or waiting for something to turn up — has stopped, as the
 *  launch's header counts it (`../core/automations`'s `launchPause`). */
function SeatChip({ state, held, pausing, silence }: { state: SeatState; held: boolean; pausing: boolean; silence: Silence }) {
  const attn = attnOf(state, silence);
  if (state === "paused" || (held && state === "waiting")) {
    return <span className="runseat__chip" data-state="paused">{t("auto.run.roles.stopped")}</span>;
  }
  // The run's own pause, asked for at the end of the action it is on: its seat says so, for the
  // launch's header says nothing of any one run (`AMB-D-1141`).
  if (pausing && state !== "failed") {
    return <span className="runseat__chip" data-state="pausing">{t("auto.run.pausing")}</span>;
  }
  if (state === "asks" || state === "failed") {
    return (
      <span className="runseat__chip" data-state={state} data-attn={attn ?? undefined}>
        {t(state === "asks" ? "auto.run.roles.asks" : "auto.run.roles.failed")}
      </span>
    );
  }
  if (silence.stage === 0 || silence.for === null) return null;
  return (
    <span className="runseat__chip" data-quiet={silence.stage} data-attn={attn ?? undefined}>
      <Icon name="clock" />
      {tf("auto.run.roles.quiet", { time: minutesOf(silence.for) })}
    </span>
  );
}

/** How long a seat's round has run, or its terminal has been quiet, in whole minutes, the way the
 *  locale writes a number of minutes. */
export function minutesOf(ms: number): string {
  return formatNumber(Math.max(0, Math.floor(ms / 60_000)), { style: "unit", unit: "minute", unitDisplay: "narrow" });
}

/** One seat at work of the role `role`, pressed to turn the pane to its run's terminal where `onOpen` is
 *  given: its task and its time on the first line, the run's number and its step on the second. */
function SeatRow({ role, n, seat, held, front, now, silence, onOpen }: {
  role: string; n: number; seat: Seat; held: boolean; front: boolean; now: number; silence: Silence;
  onOpen?: (run: number) => void;
}) {
  const quiet = silence.stage > 0;
  const going = underWay(seat.state);
  const ran = seat.since !== null && going && !quiet && seat.state !== "asks" ? minutesOf(now - seat.since) : null;
  const body = (
    <>
      <span className="runseat__task" title={seat.task ?? undefined}>{seat.task ?? ""}</span>
      <span className="runseat__end">
        <SeatChip state={seat.state} held={held} pausing={seat.pausing} silence={silence} />
        {ran !== null && (
          <span className="runseat__time">
            {tf("face.elapsed", { time: ran })}
            {seat.state === "running" && (
              <span className="runroles__pulse" role="img" aria-label={t("auto.run.roles.working")} />
            )}
          </span>
        )}
      </span>
      <span className="runseat__step">
        {/* The run's number is the same in every language, written the way a reader would type it into
            the tabs' search. */}
        <span className="runseat__run">#{seat.run}</span>
        {seat.step !== null && <span className="runseat__stepname">{`\u3000${seat.step}`}</span>}
        {seat.step !== null && seat.by !== null && <StepBadge by={seat.by} cleanRoom={seat.cleanRoom} />}
      </span>
      {seat.to.map((to) => (
        <span key={to} className="runseat__hand">{tf("auto.run.roles.handsTo", { role: to })}</span>
      ))}
      {held && going && <span className="runseat__last">{t("auto.run.roles.lastTask")}</span>}
      {seat.next !== null && (
        <span className="runseat__next">{tf("auto.run.roles.nextVersion", { version: seat.next })}</span>
      )}
    </>
  );
  const shared = {
    className: "runseat",
    "data-run": seat.run,
    "data-state": seat.state,
    "data-quiet": quiet ? silence.stage : undefined,
  };
  return (
    <li>
      {onOpen === undefined ? (
        <div {...shared}>{body}</div>
      ) : (
        <button
          type="button"
          {...shared}
          aria-current={front ? "true" : undefined}
          aria-label={tf("auto.run.seatOpen", { role, n, task: seat.task ?? seat.step ?? "" })}
          onClick={() => onOpen(seat.run)}
        >
          {body}
        </button>
      )}
    </li>
  );
}

/** How the square of a seat holding `seat` is filled: empty where it is free, or its round is paused or
 *  waiting; in the stop colour where it failed. */
function squareOf(seat: Seat | undefined, silence: Silence | undefined): "on" | "asks" | "stall" | "failed" | undefined {
  if (seat === undefined) return undefined;
  if (seat.state === "failed") return "failed";
  if (!underWay(seat.state)) return undefined;
  if (seat.state === "asks") return "asks";
  return (silence?.stage ?? 0) > 0 ? "stall" : "on";
}

/** The "⋯" at the end of a desk's head, and of a launch's header (`./LaunchHead`): three dots, drawn. */
export function Dots() {
  return (
    <svg viewBox="0 0 16 16" aria-hidden="true">
      <circle cx="3.5" cy="8" r="1.4" fill="currentColor" />
      <circle cx="8" cy="8" r="1.4" fill="currentColor" />
      <circle cx="12.5" cy="8" r="1.4" fill="currentColor" />
    </svg>
  );
}

/** "Stop after the task", drawn: two bars. */
function PauseMark() {
  return (
    <svg viewBox="0 0 16 16" aria-hidden="true">
      <rect x="4" y="3" width="2.5" height="10" rx="1" fill="currentColor" />
      <rect x="9.5" y="3" width="2.5" height="10" rx="1" fill="currentColor" />
    </svg>
  );
}

/** "Resume", drawn: a triangle pointing on. */
function PlayMark() {
  return (
    <svg viewBox="0 0 16 16" aria-hidden="true">
      <path d="M5 3.5v9l7.5-4.5z" fill="currentColor" />
    </svg>
  );
}

/**
 * **What the line in the heed colour under a desk's head says**: the cut still letting seats go, where
 * the role is not stopped. Null for the rest.
 */
export function deskLetGo(desk: Desk): string | null {
  const control = desk.control;
  if (control === null || control.toLetGo === 0 || desk.held) return null;
  return tf("auto.run.roles.letGo", { u: control.underWay, n: desk.headcount, k: control.toLetGo });
}

/**
 * **What the line under a desk's head says of the run limit** (`AMB-D-1145`): that the role waits for
 * it, with the limit. Null where it does not wait for it.
 */
export function deskAtLimit(desk: Desk): string | null {
  return desk.atLimit === null ? null : tf("auto.run.roles.atRunLimit", { n: desk.atLimit });
}

/**
 * **The role's menu**, hung under the right end of its "⋯" at `at`. One press at a time: a second
 * landing while the first is on its way would be answered off a role that has already moved. A refusal
 * is said on the toast.
 */
function DeskMenu({ desk, role, control, at, from, onClose }: {
  desk: Desk; role: number; control: DeskControl; at: { x: number; y: number };
  from: RefObject<HTMLButtonElement | null>; onClose: () => void;
}) {
  const [pressing, setPressing] = useState(false);
  const [applying, setApplying] = useState(false);
  // The number in the box, written to the launch only on "Apply". It follows the launch's headcount
  // where the box has not been moved off it.
  const [draft, setDraft] = useState(desk.headcount);
  const [seen, setSeen] = useState(desk.headcount);
  if (desk.headcount !== seen) {
    setSeen(desk.headcount);
    if (draft === seen) setDraft(desk.headcount);
  }
  const [refused, setRefused] = useState(false);
  const press = async (act: () => Promise<void>) => {
    setPressing(true);
    try {
      await act();
    } catch (e) {
      pushNotice(errText(e));
    } finally {
      setPressing(false);
    }
  };
  const changed = !refused && draft !== desk.headcount;
  const apply = () => {
    if (pressing || !changed) return;
    setApplying(true);
    void press(() => setLaunchHeadcount(control.launch, role, draft)).finally(() => setApplying(false));
  };
  const reset = () => {
    setDraft(control.defined);
    void press(() => resetLaunchHeadcount(control.launch, role));
  };
  const hold = () => {
    onClose();
    void press(() => (control.held ? releaseLaunchRole : holdLaunchRole)(control.launch, role));
  };
  const holdHelp = control.paused
    ? "auto.run.roles.pausedHelp"
    : control.held ? "auto.run.roles.releaseHelp" : "auto.run.roles.holdHelp";
  return (
    <Menu
      at={at}
      align="end"
      kind="dialog"
      label={tf("auto.run.roles.menu", { name: desk.name })}
      from={from}
      className="menu--panel runmenu"
      onClose={onClose}
    >
      <div className="menu__head">
        <RoleIcon role={desk} size={18} />
        <span>{desk.name}</span>
      </div>
      <div className="menu__sec">
        <span className="menu__label">{t("auto.run.roles.menuHeadcount")}</span>
        <div className="menu__row">
          <Stepper
            small
            value={draft}
            min={1}
            max={control.max}
            label={tf("auto.run.roles.menuHeadcountOf", { name: desk.name })}
            valueTemplate={t("auto.side.headcountValue")}
            lessLabel={t("auto.side.headcountLess")}
            moreLabel={t("auto.side.headcountMore")}
            onStep={setDraft}
            onRefused={setRefused}
          />
          <button type="button" className="btn menu__apply" disabled={pressing || !changed} onClick={apply}>
            {t(applying ? "auto.run.roles.menuApplying" : "auto.run.roles.menuApply")}
          </button>
          <span className="menu__hint">{tf("auto.run.roles.menuDefined", { n: control.defined })}</span>
        </div>
        {changed && (
          <p className="menu__change" role="status">
            {tf("auto.run.roles.menuChange", { from: desk.headcount, to: draft })}
          </p>
        )}
        <p className="menu__help">{t("auto.run.roles.menuHelp")}</p>
        {desk.headcount !== control.defined && (
          <button type="button" className="menu__reset" disabled={pressing} onClick={reset}>
            {t("auto.run.roles.menuReset")}
          </button>
        )}
      </div>
      <div className="menu__sec">
        <MenuItem off={control.paused || pressing} onClick={hold}>
          {control.held ? <PlayMark /> : <PauseMark />}
          <span className="menu__title">{t(control.held ? "auto.launch.resume" : "auto.run.roles.held")}</span>
          <span className="menu__desc">{t(holdHelp)}</span>
        </MenuItem>
      </div>
    </Menu>
  );
}

/** Where a menu hung under the right end of the button `button` stands: its top right corner, a little
 *  below the button. */
export function underEnd(button: HTMLElement): { x: number; y: number } {
  const box = button.getBoundingClientRect();
  return { x: box.right, y: box.bottom + 6 };
}

/** One role with a task: its head, a row per seat at work, the tasks waiting for it, its tasks stopped,
 *  and its tasks waiting for a person. */
function DeskView({ desk, front, now, silenceAt, onOpen, menuAt, onMenu }: {
  desk: Desk; front: number | null; now: number; silenceAt: (seat: Seat) => Silence; onOpen?: (run: number) => void;
  /** Where its menu is open, or null where it is not. */
  menuAt: { x: number; y: number } | null;
  /** Open its menu at a place, or close it with null. */
  onMenu: (at: { x: number; y: number } | null) => void;
}) {
  const more = useRef<HTMLButtonElement>(null);
  const letGo = deskLetGo(desk);
  const atLimit = deskAtLimit(desk);
  const silences = desk.seats.map(silenceAt);
  const asks = desk.seats.some((seat) => seat.state === "asks");
  const stalled = silences.some((one) => one.stage > 0);
  // At work is under way: a seat failed, paused or waiting holds its place but is not counted.
  const working = desk.seats.filter((seat) => underWay(seat.state)).length;
  // A square per seat: as many as the headcount, or as many as are at work where that is more.
  const squares = Array.from({ length: Math.max(desk.headcount, desk.seats.length) }, (_, at) => desk.seats[at]);
  return (
    <li
      className="runroles__desk"
      data-role={desk.role ?? undefined}
      data-state={asks ? "asks" : desk.stopped.length > 0 ? "stop" : stalled ? "stall" : undefined}
      data-held={desk.heldAlone || undefined}
    >
      <div className="runroles__head">
        <RoleIcon role={desk} size={22} />
        <span className="runroles__name" title={desk.name}>{desk.name}</span>
        <span className="runroles__staff" title={tf("auto.run.roles.staff", { n: working, m: desk.headcount })}>
          {working} / {desk.headcount}
        </span>
        <span className="runroles__squares" aria-hidden="true">
          {squares.map((seat, at) => (
            <i
              key={at}
              data-state={squareOf(seat, silences[at])}
            />
          ))}
        </span>
        {desk.control !== null && desk.role !== null && (
          <button
            type="button"
            className="runroles__more"
            ref={more}
            aria-haspopup="dialog"
            aria-expanded={menuAt !== null}
            aria-label={tf("auto.run.roles.menu", { name: desk.name })}
            onClick={(e) => {
              // Focused by hand, as a press does not focus a button in every web view: the menu gives
              // the focus back to what held it when it opened.
              e.currentTarget.focus();
              onMenu(menuAt === null ? underEnd(e.currentTarget) : null);
            }}
          >
            <Dots />
          </button>
        )}
        {menuAt !== null && desk.control !== null && desk.role !== null && (
          <DeskMenu
            desk={desk}
            role={desk.role}
            control={desk.control}
            at={menuAt}
            from={more}
            onClose={() => onMenu(null)}
          />
        )}
      </div>
      {desk.heldAlone && <span className="runroles__held">{t("auto.run.roles.held")}</span>}
      {(letGo !== null || atLimit !== null) && (
        <div className="runroles__notes">
          {letGo !== null && <span className="runroles__letgo">{letGo}</span>}
          {atLimit !== null && <span className="runroles__atlimit" role="status">{atLimit}</span>}
        </div>
      )}
      {desk.seats.length > 0 && (
        <ul className="runroles__seats">
          {desk.seats.map((seat, at) => (
            <SeatRow
              key={seat.run}
              role={desk.name}
              n={at + 1}
              seat={seat}
              held={desk.held}
              front={seat.run === front}
              now={now}
              silence={silences[at]!}
              onOpen={onOpen}
            />
          ))}
        </ul>
      )}
      {(desk.waiting > 0 || desk.stopped.length > 0 || desk.awaits !== null) && (
        <div className="runroles__stack">
          {desk.waiting > 0 && (
            <span className="runroles__stackhead">
              <span className="runroles__sheets" aria-hidden="true" />
              <span>{withBold("auto.run.roles.waiting", desk.waiting)}</span>
            </span>
          )}
          {desk.waiting > 0 && desk.first.map((task) => (
            <span
              key={task.key}
              className="runroles__waiting"
              data-from={task.from === null ? undefined : true}
              title={`${task.ref} ${task.title}`.trim()}
            >
              {task.ref} {task.title}
              {task.from !== null && `\u3000${tf("auto.run.roles.from", { role: task.from })}`}
            </span>
          ))}
          {desk.waiting > desk.first.length && (
            <span className="runroles__waiting">{tf("auto.run.roles.more", { n: desk.waiting - desk.first.length })}</span>
          )}
          {desk.stopped.length > 0 && (
            <span className="runroles__stackhead runroles__stackhead--stopped">
              <span>{withBold("auto.run.roles.stoppedTasks", desk.stopped.length)}</span>
            </span>
          )}
          {desk.stopped.map((task) => (
            <span key={task.ref} className="runroles__waiting" data-stopped title={`${task.ref} ${task.title}`}>
              {task.ref} {task.title}
            </span>
          ))}
          {desk.awaits !== null && <AwaitsPerson awaits={desk.awaits} />}
        </div>
      )}
    </li>
  );
}

/**
 * **What a role on the bar says after its name**: its headcount, then — each after a "・" — how many
 * pending starts wait for it, and when a trigger next starts it, the nearer hand first.
 */
function IdleWords({ headcount, pending, next }: { headcount: number | null; pending: number; next: string | null }) {
  const words: { key: string; text: string; title?: string }[] = [];
  if (pending > 0) words.push({ key: "pending", text: tf("auto.run.roles.idlePending", { n: pending }) });
  if (next !== null) {
    words.push({
      key: "next",
      text: tf("auto.run.roles.idleNext", { at: nextAtShort(next) }),
      title: tf("auto.run.roles.idleNext", { at: nextAtLabel(next) }),
    });
  }
  if (headcount === null && words.length === 0) return null;
  return (
    <span className="runroles__idlecountone">
      {headcount !== null && tf("auto.run.roles.headcount", { n: headcount })}
      {words.map((word) => (
        <Fragment key={word.key}>
          {t("auto.run.roles.idleSep")}
          <span className={`runroles__idle${word.key}`} title={word.title}>{word.text}</span>
        </Fragment>
      ))}
    </span>
  );
}

/**
 * **A role's tasks waiting for a person's hand** (`AMB-D-1144`, `AMB-D-1155`): how many, and nothing to
 * press — a person looks for them in the list of tasks.
 */
function AwaitsPerson({ awaits }: { awaits: AutomationAwaitsPersonDto }) {
  return <span className="runroles__awaits">{tf("auto.run.roles.awaitsPerson", { n: awaits.tasks })}</span>;
}

/**
 * Drawn again only when what it reads of the run changes: the run's words are built afresh on each
 * draw of the workspace, and drawing every pane's desks again on each of those would slow the typing
 * in the panes around it.
 *
 * `lastOutput` reads when the terminal in front last printed (`../talk/plate`). It is read at each tick
 * rather than handed in as a value, because the terminal prints far more often than the desks are
 * drawn. The seats out of sight are read off Rust's terminals (`../talk/runOutputs`).
 *
 * `expected` is how long each run's step is expected to take, in minutes, by the name its terminal
 * goes by (`runFrameId`), as the step was told to the face.
 */
export const RunRoles = memo(
  function RunRoles({ run, project, launch = null, onOpen, lastOutput, expected }: {
    /** The seat in front; null on a launch's pane no seat has arrived on yet (`../talk/layout`'s
     *  `stoodForLaunch`), whose roles are drawn off the launch alone. */
    run: Say | null;
    project: number;
    /** The launch the pane draws; null for a run kept from before launches were, which sits in no seat. */
    launch?: number | null;
    /** Turn the pane to the terminal of the run `run` — its own, or another seat's of its launch. */
    onOpen?: (run: number) => void;
    lastOutput?: () => number | null;
    expected?: ReadonlyMap<string, number>;
  }) {
    const roles = useProjectRoles(project);
    const launchState = useLaunchState(launch);
    // A launch not read back yet draws nothing rather than the run alone, which it would then take back.
    const reading = launch !== null && launchState === null;
    // When each role's triggers next start it — read for a launch's roles alone.
    const triggers = useTriggerList(project);
    useTriggerTurn(triggers);
    const nextStarts = useMemo(() => nextStartsByRole(triggers, launchState?.automation ?? null), [triggers, launchState?.automation]);
    const { desks, idle } = useMemo(
      () => (launchState !== null
        ? desksOf(launchState, run)
        : reading || run === null ? { desks: [], idle: [] } : runDesks(run, roles)),
      [launchState, reading, run, roles],
    );
    // The one role whose menu is open, and where; one at a time.
    const [menu, setMenu] = useState<{ role: number | null; at: { x: number; y: number } } | null>(null);
    // The roles of the desks drawn last, in the order they stood in. A launch's desks taken down — its
    // project left, or the pane turned to its terminal — come back in the order kept for it
    // (`./deskOrders`); a pane opened, with nothing kept, begins in the order the roles are defined in.
    const placed = useRef<readonly (number | null)[] | null>(launch === null ? null : deskOrderOf(launch));
    const ordered = useMemo(() => deskOrder(placed.current, desks), [desks]);
    placed.current = ordered.map((desk) => desk.role);
    if (launch !== null) keepDeskOrder(launch, placed.current);
    const room = useRef<HTMLDivElement>(null);
    const list = useRef<HTMLUListElement>(null);
    const unseen = useUnseen(room);
    useDeskMotion(list);
    // No more to a row than the automation has roles: a place in it no role can stand in is not drawn.
    const columns = Math.min(useColumns(room), Math.max(1, desks.length + idle.length));
    const jump = (up: boolean) => {
      if (room.current !== null) scrollToUnseen(room.current, up);
    };
    // The clock ticks while a seat is at work: for its time, and for how long its terminal has been
    // quiet, which is measured whether or not the round's start was read.
    const now = useNow(desks.some((desk) => desk.seats.some((seat) => underWay(seat.state))));
    // The terminals out of sight are read only while a seat out of sight is at work.
    const outputs = useRunOutputs(desks.some((desk) => desk.seats.some((seat) => seat.run !== run?.run && underWay(seat.state))));
    const last = lastOutput?.() ?? null;
    // The terminal in front is the pane's own, and newer than the last reading; the rest are Rust's.
    const silenceAt = (seat: Seat) => run !== null && seat.run === run.run
      ? silenceOf(seat.state, last ?? outputs.get(seat.run) ?? null, now, run.expectedMinutes ?? expected?.get(runFrameId(seat.run)) ?? null)
      : silenceOf(seat.state, outputs.get(seat.run) ?? null, now, expected?.get(runFrameId(seat.run)) ?? null);
    return (
      <div className="runroles" aria-label={t("auto.run.faceRoles")} role="region">
        <div className="runroles__view">
          <div className="runroles__room" ref={room}>
            {desks.length === 0 ? (
              !reading && <p className="runroles__none">{t("auto.run.roles.none")}</p>
            ) : (
              <ul className="runroles__desks" ref={list} style={{ "--runroles-columns": columns } as CSSProperties}>
                {ordered.map((desk) => (
                  <DeskView
                    key={desk.role ?? "run"}
                    desk={desk}
                    front={run?.run ?? null}
                    now={now}
                    silenceAt={silenceAt}
                    onOpen={onOpen}
                    menuAt={menu !== null && menu.role === desk.role ? menu.at : null}
                    onMenu={(at) => setMenu(at === null ? null : { role: desk.role, at })}
                  />
                ))}
              </ul>
            )}
            {/* In the room, under the desks: at the room's foot while they leave it height to spare,
                straight under them once they fill it. However many it holds, it scrolls with them and
                never takes their height. */}
            {idle.length > 0 && (
              <div className="runroles__idle">
                <span className="runroles__idlecount">{tf("auto.run.roles.idle", { n: idle.length })}</span>
                {idle.map((role) => (
                  <div key={role.role} className="runroles__idleone" data-role={role.role}>
                    <span className="runroles__idlename">
                      <RoleIcon role={role} size={18} />
                      {role.name}
                      <IdleWords headcount={role.headcount} pending={role.pending} next={nextStarts.get(role.role) ?? null} />
                    </span>
                    {role.awaits !== null && <AwaitsPerson awaits={role.awaits} />}
                  </div>
                ))}
              </div>
            )}
          </div>
          <UnseenNotice attns={unseen.up} up onPress={() => jump(true)} />
          <UnseenNotice attns={unseen.down} up={false} onPress={() => jump(false)} />
        </div>
      </div>
    );
  },
  // `onOpen` and `lastOutput` are made afresh on each draw and do the same thing on each, so they are
  // not compared — only whether there is one.
  (before, after) =>
    before.project === after.project &&
    before.launch === after.launch &&
    (before.onOpen === undefined) === (after.onOpen === undefined) &&
    (before.lastOutput === undefined) === (after.lastOutput === undefined) &&
    before.expected === after.expected &&
    sameFront(before.run, after.run),
);

/** Whether two seats in front draw the same desks — both none, or the same run said the same way. */
function sameFront(a: Say | null, b: Say | null): boolean {
  if (a === null || b === null) return a === b;
  return (
    a.run === b.run &&
    a.automation === b.automation &&
    a.automationId === b.automationId &&
    a.step === b.step &&
    a.stepBy === b.stepBy &&
    a.cleanRoom === b.cleanRoom &&
    a.interactive === b.interactive &&
    a.expectedMinutes === b.expectedMinutes &&
    a.task?.ref === b.task?.ref &&
    a.task?.title === b.task?.title &&
    a.round?.role === b.round?.role &&
    a.round?.startedAt === b.round?.startedAt &&
    a.state?.status === b.state?.status &&
    a.state?.word === b.state?.word &&
    (a.state?.waiting === true) === (b.state?.waiting === true)
  );
}

/** **Which seat the run `run` sits in** in the launch `launch` — its role and its number from 1 — or
 *  null where it sits in none of them. */
export function seatOf(launch: AutomationLaunchStateDto | null, run: number): { role: string; n: number } | null {
  for (const role of launch?.roles ?? []) {
    const at = role.runs.findIndex((one) => one.run === run);
    if (at >= 0) return { role: role.name, n: at + 1 };
  }
  return null;
}

/**
 * **The bar over a run's terminal**: the way back to the roles, whose round this is — its role, its
 * seat, its task — what step it is on, said to have failed where the run failed on it, how long the
 * round has run and, where a step that may wait for a person turned the pane (`byStep`), the line
 * that says so.
 */
export function RunTermBar({ run, project, launch, byStep, onBack }: {
  run: Say;
  project: number;
  /** The launch the pane draws, which the seat's number is read off; null for a run kept from before
   *  launches were. */
  launch: number | null;
  byStep: boolean;
  onBack: () => void;
}) {
  const roles = useProjectRoles(project);
  const state = useLaunchState(launch);
  const seat = useMemo(() => seatOf(state, run.run), [state, run.run]);
  const own = run.round?.role ?? null;
  const role = own === null ? undefined : roles.find((one) => one.id === own);
  const name = role?.name ?? run.automation;
  // The time is the round's, counted while it is under way, as on its seat.
  const status = run.state?.status ?? "running";
  const going = status === "running" && run.state?.waiting !== true;
  const since = run.round?.startedAt ?? run.startedAt;
  const now = useNow(going && since !== null);
  const ran = going && since !== null ? clockOf(now - since) : null;
  const head = [
    name,
    seat === null ? null : tf("auto.run.seat", { n: seat.n }),
    run.task === null ? null : `${run.task.ref} ${run.task.title}`,
  ].filter((one) => one !== null).join(" ・ ");
  return (
    <div className="runterm">
      <div className="runterm__head">
        <button type="button" className="runterm__back" onClick={onBack}>
          {t("auto.run.backToRoles")}
        </button>
        {role === undefined ? <Icon name="robot" /> : <RoleIcon role={role} size={18} />}
        <span className="runterm__body">
          <span className="runterm__task">{head}</span>
          {run.step !== "" && (
            <span className="runterm__step">
              <span className="runterm__stepname">
                {run.state?.status === "failed" ? tf("auto.run.stepFailed", { step: run.step }) : run.step}
              </span>
              {run.stepBy !== null && <StepBadge by={run.stepBy} cleanRoom={run.cleanRoom} />}
            </span>
          )}
        </span>
        {ran !== null && (
          <span className="runterm__time">
            {tf("face.elapsed", { time: ran })}
            {!run.interactive && (
              <span className="runroles__pulse" role="img" aria-label={t("auto.run.roles.working")} />
            )}
          </span>
        )}
      </div>
      {byStep && (
        <p className="runterm__notice" role="status">
          {tf("auto.run.turnedForStep", { role: name })}
        </p>
      )}
    </div>
  );
}

/**
 * **How a failed round's terminal ended**, as the lines written under what it left to be read: that its
 * program ended — with the code it ended with, where that was heard — and where Amenbo filed the
 * failure. They are the terminal's last lines (`../talk/terminal` `mountTail`), on the terminal face of a
 * failed run only, the one a person opens from the task the round was filed as
 * (`../screens/TaskDetailPane`).
 */
export function useRoundFellLines(run: Say | null, project: number, code: number | null): string[] {
  const roles = useProjectRoles(project);
  return useMemo(() => {
    if (run === null) return [];
    const ended = code === null ? t("face.endedNoCode") : tf("face.endedCode", { code: String(code) });
    const filed = filedInTerminal(run, roles);
    return filed === null ? [ended] : [ended, filed];
  }, [run, roles, code]);
}

/**
 * **Where Amenbo filed a failed round, as its terminal's last line says it** — to the role it was filed
 * to, to a person, or to neither where that role is gone. Null where the run filed nothing. It is read
 * off the round's incident alone, not off the desks: a round of an automation that gives it no role
 * sits at no role's desk, and is filed all the same.
 */
function filedInTerminal(run: Say, roles: readonly TaskRoleDto[]): string | null {
  const incident = run.round?.incident;
  if (incident === undefined) return null;
  const to = incident.role === null ? undefined : roles.find((role) => role.id === incident.role);
  if (to !== undefined) return tf("auto.run.term.filedRole", { to: to.name });
  if (incident.person) return t("auto.run.term.filedPerson");
  return t("auto.run.term.filed");
}
