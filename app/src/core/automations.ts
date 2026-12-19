// The automations screen's own seam: a project's definitions, one definition whole, whether that one
// could be started, the library the actions on it are placed from, one library action whole — and the
// writes that are not the screen's at all, a run being paused, picked up or cancelled from the pane it
// is drawn in.
//
// **Three layers, and each write names the one the field lives on** (`AMB-D-949`): a placement is a
// spot on the picture, what it declares is its action's, and what it runs on is that action's step.
//
// It sits beside `core/reads.ts` rather than in it because what it reads is a different shape of
// thing: a task list is paged and an automation is not. An automation is tens of rows, and the build
// screen's picture, its panel and its launch check all walk the same definition — so it is fetched
// whole, once, and every part of the screen reads that one answer. One library action is fetched the
// same way, by the screen its steps are built in (`AMB-T-5315`).
//
// **The writes here sit beside their reads** rather than in `core/mutations`, because what they are
// about is this screen and nothing else. What the screen's own write does not do for itself is the
// invalidation — the ack goes through `mutations.invokeAck`, the same road every other write takes.
// The run's moves are pressed from a pane rather than from this screen, and ack all the same: the
// pane pressed redraws on the ack rather than on the change feed, which can arrive tens of seconds
// late (`forceCancelRun`).
//
// **The launch check is read, not worked out here.** The rules live in core, where the launch itself
// reads them (`amenbo_core::ops::automation_run::check`), so what a screen says is in the way and
// what a press refuses cannot come to disagree. What this side supplies is the one fact the store
// cannot answer: which agents this machine can actually start.
import { useEffect, useMemo, useState } from "react";
import { invalidateQueries, useQuery } from "./query";
import { inTauri } from "./snapshot";
import { invoke } from "./ipc";
import { confirmDialog } from "./dialog";
import { isErr, t } from "./i18n";
import { invokeAck, invokeForAck, type WriteAck } from "./mutations";
import { told } from "./automationSave";
import { useVisible } from "./visible";
import type {
  AutomationActionCardDto,
  AutomationActionDetailDto,
  AutomationBuiltinDto,
  AutomationCardDto,
  AutomationCfgDto,
  AutomationDetailDto,
  AutomationEdgeDto,
  AutomationFailuresToDto,
  AutomationHeldBackDto,
  AutomationHistoryDto,
  AutomationLaunchAsksDto,
  AutomationLaunchCheckDto,
  AutomationLaunchStateDto,
  AutomationLiveLaunchDto,
  AutomationPortDto,
  AutomationRewriteDto,
  AutomationRoleDto,
  AutomationRunCardDto,
  AutomationRunHistoryDto,
  AutomationRunStartedDto,
  AutomationTestRunDto,
  AutomationTriggerDto,
  AutomationTriggerHoldForDto,
  AutomationTriggerInputDto,
  AutomationTriggerListDto,
  AutomationTriggerRowDto,
  AutomationTriggerTriedDto,
  EveryAutomationActionCardDto,
  EveryAutomationCardDto,
  WakeDto,
} from "../bindings/bindings";

/** Every write on a definition goes through these two rather than `mutations` directly, so the build
 *  screens hear what became of it (`./automationSave`). */
function ack(cmd: string, args: Record<string, unknown>): Promise<void> {
  return told(() => invokeAck(cmd, args));
}
function forAck(cmd: string, args: Record<string, unknown>) {
  return told(() => invokeForAck(cmd, args));
}

/** What kind of answer a setting takes, as the definition declares it. */
export type CfgKind = AutomationCfgDto["kind"];

/** A project's automations, in the order they were placed in. */
export async function fetchAutomations(projectId: number): Promise<AutomationCardDto[]> {
  if (!inTauri()) return [];
  return invoke<AutomationCardDto[]>("automation_page", { projectId });
}

/** Subscribing read of a project's automations. */
export function useAutomations(projectId: number | null): AutomationCardDto[] {
  const { data } = useQuery<AutomationCardDto[]>(
    ["automations", projectId ?? null],
    () => (projectId === null ? Promise.resolve([]) : fetchAutomations(projectId)),
  );
  return data ?? [];
}

/**
 * **The automations of every project**, each with the project it is in — the list with every project
 * picked (`AMB-D-992`).
 *
 * Its key starts with `automations` like the one project's, so a write that says it moved the
 * automations re-reads both lists.
 */
export function useEveryAutomation(): EveryAutomationCardDto[] {
  const { data } = useQuery<EveryAutomationCardDto[]>(["automations", "everywhere"], () =>
    inTauri() ? invoke<EveryAutomationCardDto[]>("automation_page_everywhere") : Promise.resolve([]),
  );
  return data ?? [];
}

/**
 * **Make an automation** in this project, and answer with its id so the screen can open the build
 * screen on it.
 *
 * A name is the whole press. There are no steps and no entry yet, and what refuses to launch one in
 * that state is the launch check rather than this — an automation is built in whatever order its
 * author likes (`amenbo_core::ops::automation::add`).
 *
 * The id is lifted out of the ack the write already returns (`./mutations`), so the list and the new
 * definition arrive from one call. `null` outside Tauri, where the browser mock holds no
 * automations.
 */
export async function addAutomation(projectId: number, name: string): Promise<number | null> {
  if (!inTauri()) return null;
  const ack = await forAck("automation_add", { projectId, name });
  return ack.automations[0] ?? null;
}

/**
 * **Take an automation in from the file at `src`, as a new one** in this project, and answer with its
 * id so the screen can open the build screen on it.
 *
 * Nothing in the file is matched against what is already here: the automation and the actions it
 * places are all made anew, the library's in the library and the project's in this project
 * (`amenbo_core::ops::automation_import`). `null` outside Tauri, where there is no file to read.
 */
export async function importAutomation(projectId: number, src: string): Promise<number | null> {
  if (!inTauri()) return null;
  const ack = await forAck("automation_import", { projectId, src });
  return ack.automations[0] ?? null;
}

/**
 * **Rename an automation, rewrite its notes, put it out of the way, or choose who a failed round is
 * filed to and what it is classified under.** Only what is passed is written.
 *
 * Archiving takes nothing away and stops nothing already running. It keeps a definition nobody
 * launches any more out of a reader's way, and the row stays in the list with the mark on it —
 * which is what the list draws, rather than dropping the row.
 *
 * `failuresTo` is the person or a role of this automation. There is no choosing nobody: a launch is
 * refused without one, so it only ever moves from one to another.
 *
 * `failureValues` is the whole classification a failed round's task is filed with, by value ids, at
 * most one an axis — `[]` for none. A required axis left empty is written all the same; the save and
 * the launch check refuse it.
 */
export async function editAutomation(
  id: number,
  patch: {
    name?: string;
    notes?: string;
    archived?: boolean;
    failuresTo?: AutomationFailuresToDto;
    failureValues?: number[];
  },
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_edit", {
    id,
    name: patch.name ?? null,
    notes: patch.notes ?? null,
    archived: patch.archived ?? null,
    failuresTo: patch.failuresTo ?? null,
    failureValues: patch.failureValues ?? null,
  });
}

/**
 * **Write the most runs that go at once across an automation's roles** — `null` for no limit
 * (`AMB-D-1145`). Like a role's headcount it is part of the draft, and the next launch goes with it once
 * it is saved. Core refuses a limit outside 1 to the cap, the cap being the detail's `maxRunLimit`.
 */
export async function setAutomationRunLimit(id: number, limit: number | null): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_run_limit_set", { id, limit });
}

/**
 * **Turn the ranking of an automation's roles on or off** (`AMB-D-1267`). Turned on with no role
 * numbered yet, core numbers them in the order they are defined in; turned off, the numbers stay. Part of
 * the draft, like the run limit.
 */
export async function setAutomationPrioritized(id: number, on: boolean): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_prioritized_set", { id, on });
}

/**
 * **Rank an automation's roles in the order `roleIds` names them**, the first the top (`AMB-D-1267`).
 * Every role is named once: core refuses one left out or named twice, writing nothing.
 */
export async function setAutomationPriorityOrder(id: number, roleIds: readonly number[]): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_priority_order_set", { id, roleIds });
}

/**
 * **Add a trigger to an automation**, after the ones it already has and enabled — what files a task
 * on its own and starts a run of this automation with it. When it is next asked is counted from the
 * write, so it is not passed. What core refuses — a wait under a minute, a task with no title, a role
 * of another automation — reaches the caller as core's own sentence.
 */
export async function addAutomationTrigger(
  automationId: number,
  trigger: AutomationTriggerInputDto,
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_trigger_add", { automationId, trigger });
}

/**
 * **Write one trigger afresh**, named by its id. It keeps its place among the automation's triggers,
 * whether it is enabled and when it last filed a task. Core's refusals reach the caller as they are.
 */
export async function updateAutomationTrigger(
  triggerId: number,
  trigger: AutomationTriggerInputDto,
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_trigger_update", { triggerId, trigger });
}

/** **Take one trigger away from its automation.** The others stay as they are. */
export async function removeAutomationTrigger(triggerId: number): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_trigger_delete", { triggerId });
}

/** **Have one trigger be asked, or not.** One that is not files nothing. */
export async function setAutomationTriggerEnabled(triggerId: number, enabled: boolean): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_trigger_set_enabled", { triggerId, enabled });
}

/**
 * **Skip a trigger's next start, once** — what the notice a minute before it starts offers. Its
 * `nextAt` moves on by one interval; it stays switched on. Core refuses one that does not start on
 * time or is switched off (`AMB-D-1276`), and that refusal reaches the caller as it is.
 */
export async function skipAutomationTriggerNext(triggerId: number): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_trigger_skip_next", { triggerId });
}

/**
 * **Every trigger, listed** — every project's where `projectId` is `null`, that project's otherwise —
 * with what holds each back and the count of them, as the "triggers" tab draws them (`AMB-D-1275`).
 * It is core's own list, the one the CLI reads, so the tab and the terminal say the same.
 */
export async function fetchTriggerList(projectId: number | null): Promise<AutomationTriggerListDto | null> {
  if (!inTauri()) return null;
  return invoke<AutomationTriggerListDto>("automation_trigger_list", { projectId });
}

/**
 * Subscribing read of the triggers listed. Null until the first answer lands. A trigger written or
 * switched, a hold of the triggers, a launch paused and a start waiting each move it, and so does a
 * task, which a condition counts (`./query`).
 */
export function useTriggerList(projectId: number | null): AutomationTriggerListDto | null {
  const { data } = useQuery<AutomationTriggerListDto | null>(
    ["automationTriggers", projectId ?? "every"],
    () => fetchTriggerList(projectId),
  );
  return data ?? null;
}

/** The longest a timer is set for. Past it the list is read again, and the wait set afresh from that. */
const LONGEST_WAIT_MS = 86_400_000;

/**
 * **When the answer of {@link useNextTriggerStart} goes stale with nothing written** — the soonest of
 * the next start itself, a hold of every project or of one running out at its `until`, and the
 * midnight that turns the next start's day into today. A hold runs out and a start comes due without
 * a row being written, so the feed never says so; it is read again at the time instead. Only instants
 * still ahead count: one gone by is what the watch is about to act on, and that act is written.
 */
export function nextTriggerTurn(list: AutomationTriggerListDto, now: number): number | null {
  const ats: number[] = [];
  const next = list.tally.nextStartAt;
  if (next) {
    ats.push(Date.parse(next));
    const day = new Date(now);
    ats.push(new Date(day.getFullYear(), day.getMonth(), day.getDate() + 1).getTime());
  }
  if (list.allProjectsHold?.until) ats.push(Date.parse(list.allProjectsHold.until));
  for (const p of list.projects) if (p.hold?.until) ats.push(Date.parse(p.hold.until));
  const ahead = ats.filter((at) => Number.isFinite(at) && at > now);
  return ahead.length === 0 ? null : Math.min(...ahead);
}

/**
 * **When a trigger next starts on its own, of every project** — the instant core counts as the next
 * start (`tally.nextStartAt` of {@link useTriggerList}, the one `automation trigger-list` prints), or
 * null where none will. The sidebar's "Automations" row says it. A hold put on or taken off moves it
 * through the feed; a hold running out, and the start's own time going by, are waited for here
 * ({@link nextTriggerTurn}).
 */
export function useNextTriggerStart(): string | null {
  const list = useTriggerList(null);
  useTriggerTurn(list);
  return list?.tally.nextStartAt ?? null;
}

/**
 * **Reads the triggers listed again at {@link nextTriggerTurn}** — when what they say goes stale with
 * nothing written. Each reader of a list that draws a time from it sets it beside the read.
 */
export function useTriggerTurn(list: AutomationTriggerListDto | null): void {
  useEffect(() => {
    if (!list) return;
    const now = Date.now();
    const turn = nextTriggerTurn(list, now);
    if (turn === null) return;
    // A second past the turn, so the write the watch makes at that instant has landed first.
    const wait = Math.min(turn - now + 1000, LONGEST_WAIT_MS);
    const timer = setTimeout(() => invalidateQueries((k) => k[0] === "automationTriggers"), wait);
    return () => clearTimeout(timer);
  }, [list]);
}

/**
 * **When a trigger aimed at each role of the automation `automationId` next starts on its own** — the
 * soonest `nextAt` of its triggers that are switched on, start on time (`AMB-D-1276`) and are held back
 * by nothing but their time, as core counts the next start. A role none of whose triggers will start so
 * is left out: one started by a condition has no time to say.
 */
export function nextStartsByRole(list: AutomationTriggerListDto | null, automationId: number | null): Map<number, string> {
  const starts = new Map<number, string>();
  if (list === null || automationId === null) return starts;
  for (const row of list.rows) {
    if (row.automationId !== automationId || row.roleId === undefined) continue;
    const free = row.held === undefined || row.held.kind === "not_yet";
    if (!row.trigger.enabled || !row.startsOnTime || !free) continue;
    const at = row.trigger.nextAt;
    const before = starts.get(row.roleId);
    if (before === undefined || Date.parse(at) < Date.parse(before)) starts.set(row.roleId, at);
  }
  return starts;
}

/** How long before a trigger starts the notice saying so comes up. */
export const STARTS_SOON_MS = 60_000;

/**
 * Whether a row starts at its `nextAt` for certain: switched on, starting on time, and held back by
 * nothing but its time — core's own test for the next start (`TriggerListRow::next_start_at`). One
 * starting on a condition is only looked at then, so it is never said to start (`AMB-D-1276`).
 */
function startsAtItsTime(row: AutomationTriggerRowDto): boolean {
  const free = row.held === undefined || row.held.kind === "not_yet";
  return row.trigger.enabled && row.startsOnTime && free;
}

/**
 * **The triggers that start within the minute ahead of `now`**, in the order they are listed — what
 * the notice a minute before a start is drawn from. One whose time has gone by is not among them: the
 * watch is about to start it, and that start is written.
 */
export function triggersStartingSoon(list: AutomationTriggerListDto, now: number): AutomationTriggerRowDto[] {
  return list.rows.filter((row) => {
    if (!startsAtItsTime(row)) return false;
    const at = Date.parse(row.trigger.nextAt);
    return Number.isFinite(at) && at - STARTS_SOON_MS <= now && now < at;
  });
}

/**
 * **When what {@link triggersStartingSoon} answers next changes with nothing written** — the soonest
 * instant still ahead at which a trigger comes within the minute, or its start goes by.
 */
export function startingSoonTurn(list: AutomationTriggerListDto, now: number): number | null {
  const ats = list.rows
    .filter(startsAtItsTime)
    .flatMap((row) => {
      const at = Date.parse(row.trigger.nextAt);
      return [at - STARTS_SOON_MS, at];
    })
    .filter((at) => Number.isFinite(at) && at > now);
  return ats.length === 0 ? null : Math.min(...ats);
}

/**
 * **The triggers starting within the minute, as of now**, of every project — kept current with no
 * write to move it: a timer is set for the next instant one comes within the minute or starts
 * ({@link startingSoonTurn}), and for a hold running out ({@link nextTriggerTurn}); the list is read
 * again then too, so a start the watch has just made is taken off.
 */
export function useTriggersStartingSoon(): AutomationTriggerRowDto[] {
  const list = useTriggerList(null);
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!list) return;
    const at = Date.now();
    const turns = [startingSoonTurn(list, at), nextTriggerTurn(list, at)].filter((x): x is number => x !== null);
    if (turns.length === 0) return;
    // A second past the turn, so the write the watch makes at a start has landed first.
    const wait = Math.min(Math.min(...turns) - at + 1000, LONGEST_WAIT_MS);
    const timer = setTimeout(() => {
      setNow(Date.now());
      invalidateQueries((k) => k[0] === "automationTriggers");
    }, wait);
    return () => clearTimeout(timer);
  }, [list, now]);
  // Read against the clock rather than `now`, which is only when the timer last went off: a list
  // that lands later is measured against the moment it is drawn.
  return list ? triggersStartingSoon(list, Date.now()) : [];
}

/**
 * **Hold the triggers** of one project, or of every project where `projectId` is `null`, for `span`
 * (`AMB-D-1275`). The hold is kept in the store, so a trigger held here is held for the CLI too.
 */
export async function holdTriggers(projectId: number | null, span: AutomationTriggerHoldForDto): Promise<void> {
  if (!inTauri()) return;
  await invokeAck("automation_triggers_hold", { projectId, span });
}

/** **Resume the triggers** of one project, or of every project where `projectId` is `null`. */
export async function resumeTriggers(projectId: number | null): Promise<void> {
  if (!inTauri()) return;
  await invokeAck("automation_triggers_resume", { projectId });
}

/**
 * **How many tasks a trigger's condition counts now, as it is typed** — the automation's project's
 * tasks matching `filter` and, where `roleId` is given, worked under that role. Nothing is saved: it
 * is what the trigger's card says beside the condition before the save. Core refuses what writing the
 * condition would refuse, and that refusal reaches the caller as it is.
 */
export async function fetchTriggerCount(
  automationId: number,
  filter: string,
  roleId: number | null,
): Promise<number | null> {
  if (!inTauri()) return null;
  // How few it waits for is not part of the count; core reads a condition whole, so one is sent.
  const condition = { filter, roleId: roleId ?? undefined, below: 1 };
  return invoke<number>("automation_trigger_count", { automationId, condition });
}

/**
 * Subscribing read of {@link fetchTriggerCount} — read again whenever what is typed changes, and
 * whenever the tasks or the automation change under it (`core/query`'s `automationTriggerCount`).
 * `count` is null until an answer lands, and outside the app; `error` is core's refusal.
 */
export function useTriggerCount(
  automationId: number,
  filter: string,
  roleId: number | null,
): { count: number | null; error: unknown } {
  const { data, error } = useQuery<number | null>(
    ["automationTriggerCount", automationId, filter, roleId],
    () => fetchTriggerCount(automationId, filter, roleId),
  );
  return { count: error === undefined ? (data ?? null) : null, error };
}

/**
 * **The axes the task a trigger would file carries no value on, which its project requires** — with
 * `values`, its classification as it is typed, before it is saved — by name, in the project's order.
 * Core counts them as the save does, the time axis given where today has a value on it. Outside the
 * app there are none.
 */
export async function fetchTriggerAxesEmpty(automationId: number, values: readonly number[]): Promise<string[]> {
  if (!inTauri()) return [];
  return invoke<string[]>("automation_trigger_axes_empty", { automationId, values });
}

/**
 * Subscribing read of {@link fetchTriggerAxesEmpty} — read again whenever what is pressed changes, and
 * whenever the project's axes or the automation change under it (`core/query`'s
 * `automationTriggerAxesEmpty`). Empty until an answer lands.
 */
export function useTriggerAxesEmpty(automationId: number, values: readonly number[]): string[] {
  const { data } = useQuery<string[]>(
    ["automationTriggerAxesEmpty", automationId, [...values].sort((a, b) => a - b).join(",")],
    () => fetchTriggerAxesEmpty(automationId, values),
  );
  return data ?? [];
}

/**
 * **Try a trigger as it is typed, before it is saved** — whether its condition holds now, what the
 * program it asks first says, and what the task it would file says. Nothing is written. `tag` names
 * this try for {@link stopTriggerTry}. Its programs may run for a long time, so the answer may be slow.
 * Core refuses what writing the trigger would refuse, and that refusal reaches the caller as it is.
 * Outside the app there is nothing to try, and `null` comes back.
 */
export async function tryAutomationTrigger(
  automationId: number,
  trigger: AutomationTriggerInputDto,
  tag: number,
): Promise<AutomationTriggerTriedDto | null> {
  if (!inTauri()) return null;
  return invoke<AutomationTriggerTriedDto>("automation_trigger_try", { automationId, trigger, tag });
}

/** **Stop the try named `tag`** ({@link tryAutomationTrigger}): its programs are stopped. */
export async function stopTriggerTry(tag: number): Promise<void> {
  if (!inTauri()) return;
  await invoke<void>("automation_trigger_try_stop", { tag });
}

/**
 * **Delete an automation and everything built into it** — its steps with their declarations and
 * the lines between them.
 *
 * **An archived one takes its runs with it**, and their rounds ({@link fetchAutomationHistory} counts
 * them). Core refuses it while one of its runs is running or paused or a launch has not ended, and
 * refuses one not archived while any run stands behind it. The refusal reaches the caller as core's
 * own sentence, which is what the screen draws.
 */
export async function deleteAutomation(id: number): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_remove", { id });
}

/**
 * **How many runs, and rounds of them, the automation `id` has behind it** — what deleting it, once
 * archived, takes away. Read before the delete, since afterwards there is nothing left to count.
 */
export async function fetchAutomationHistory(id: number): Promise<AutomationHistoryDto> {
  if (!inTauri()) return { runs: 0, rounds: 0 };
  return invoke<AutomationHistoryDto>("automation_history", { id });
}

/**
 * The library this project reaches — the device's own actions and the project's own, in one list.
 *
 * Both reaches come in one answer because both are one list on screen: what a reader is choosing
 * between is every action this automation could place, and which library holds one is a column.
 *
 * `null` is the device's library alone.
 */
export async function fetchAutomationActions(projectId: number | null): Promise<AutomationActionCardDto[]> {
  if (!inTauri()) return [];
  return invoke<AutomationActionCardDto[]>("automation_action_page", { projectId });
}

/** Subscribing read of the library this project reaches — the device's alone for `null`. */
export function useAutomationActions(projectId: number | null): AutomationActionCardDto[] {
  const { data } = useQuery<AutomationActionCardDto[]>(
    ["automationActions", projectId ?? null],
    () => fetchAutomationActions(projectId),
  );
  return data ?? [];
}

/**
 * **The library of every project** — the device's own actions first, then each project's own, each
 * row with whose shelf holds it (`null` for the device's). The list with "every project"
 * chosen (`AMB-D-992`).
 *
 * Its key starts with `automationActions` like the one project's, so a write that says it moved the
 * library re-reads both lists.
 */
export function useEveryAutomationAction(): EveryAutomationActionCardDto[] {
  const { data } = useQuery<EveryAutomationActionCardDto[]>(["automationActions", "everywhere"], () =>
    inTauri()
      ? invoke<EveryAutomationActionCardDto[]>("automation_action_page_everywhere")
      : Promise.resolve([]),
  );
  return data ?? [];
}

/**
 * **The built-ins** (`AMB-D-964`) — Amenbo's own actions, read off the code's definition rather than
 * the library, since a built-in's action is only written the first time one is placed.
 *
 * Its key starts with `automationActions` so a placement, which moves how many automations place one,
 * re-reads it with the library.
 */
export function useAutomationBuiltins(): AutomationBuiltinDto[] {
  const { data } = useQuery<AutomationBuiltinDto[]>(["automationActions", "builtins"], () =>
    inTauri() ? invoke<AutomationBuiltinDto[]>("automation_builtin_page") : Promise.resolve([]),
  );
  return data ?? [];
}

/**
 * **Put a built-in in on a line** — `insertAutomationAction` for a built-in: the way out that was
 * pressed comes to point at the new spot, and the new spot goes on to where that way out used to.
 * Its library action is written the first time any automation places it.
 *
 * `axis` is the axis the built-in that splits by one splits by, and `null` for any other: that one has
 * an action per axis (`AMB-D-973`).
 */
export async function insertAutomationBuiltin(
  edgeId: number,
  key: string,
  axis: number | null = null,
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_builtin_insert", { edgeId, key, axis });
}

/**
 * **Put a built-in on after a way out that says nothing yet** — `insertAutomationBuiltin` for a way
 * out with no line to press. `axis` as for `insertAutomationBuiltin`.
 */
export async function insertAutomationBuiltinAtExit(
  from: { boxId: number; exitName: string | null },
  key: string,
  axis: number | null = null,
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_builtin_insert_at_exit", {
    fromId: from.boxId,
    exitName: from.exitName,
    key,
    axis,
  });
}

/**
 * **Make a library action** — its name, and which library it lands in.
 *
 * `project` is `null` for the device's library, which every project on this machine reaches, and the
 * project's id for its own. **It is born empty** — no steps, no entry — and the first step, with its
 * prompt, is written in the build screen the press lands in (`../screens/AutomationActionBuildScreen`).
 */
export async function addAutomationAction(name: string, project: number | null): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_action_add", { name, project });
}

/**
 * **Make an action of the built-in that splits by its input** (`AMB-D-1234`) in `project`'s library,
 * called `name`. Core makes it with the way out for a value no way out is named as, and saves it as its
 * version 1; the values are written on it afterwards as ways out, and saved as its next version.
 */
export async function addAutomationValueSplit(name: string, project: number): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_value_split_add", { project, name });
}

/**
 * **Move a library action to another reach** — `null` for the device's library, a project's id for
 * that project's. Core refuses a move into a project while another project's automation places it,
 * naming each; the refusal reaches the caller as core's own sentence
 * (`amenbo_core::ops::automation::action_set_scope`).
 */
export async function setAutomationActionScope(id: number, projectId: number | null): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_action_set_scope", { id, projectId });
}

/**
 * **Delete a library action** and everything inside it. Core refuses it while a placement stands on
 * it, saying how many, and while a running or paused run goes by a version that uses it (`AMB-D-1219`);
 * the refusal reaches the caller as core's own sentence
 * (`amenbo_core::ops::automation::action_delete`).
 */
export async function removeAutomationAction(id: number): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_action_remove", { id });
}

/**
 * **Give up an action made on the spot** (`AMB-D-1005`): the action and the placement standing on it
 * go in one act, and the lines into the placement go back to how they were before it was placed.
 * There is no undo, so the screen asks first.
 */
export async function abandonAutomationAction(id: number): Promise<void> {
  if (!inTauri()) return;
  return invokeAck("automation_action_abandon", { id });
}

/**
 * **Save the automation as its next version.** What the build screen writes goes to its draft, and
 * this is what makes the draft the definition a launch stands on. Core refuses it with the reasons
 * the detail lists (`saveBlocks`). It goes past `told`: it writes nothing a field holds, so the head
 * reads it off the definition rather than off the write.
 */
export async function saveAutomation(id: number): Promise<void> {
  if (!inTauri()) return;
  return invokeAck("automation_save", { id });
}

/**
 * **Throw away what is written on the automation since its newest saved version.** Every row goes back
 * under the id it was saved with (`AMB-D-961`), and a placement only the draft held is gone. Core
 * refuses it for an automation nobody has saved. There is no undo, so the screen asks first.
 */
export async function discardAutomation(id: number): Promise<void> {
  if (!inTauri()) return;
  return invokeAck("automation_discard", { id });
}

/**
 * **Write the automation out as one file at `dest`** — its newest saved version with the actions it
 * places, not what is being written on it. Core refuses it for an automation nobody has saved. `dest`
 * comes through the OS save dialog, which is where overwrite confirmation happens.
 */
export async function exportAutomation(id: number, dest: string): Promise<void> {
  if (!inTauri()) return;
  return invoke<void>("automation_export", { id, dest });
}

/**
 * **Save what is inside the action as its next version.** What the action build screen writes goes to
 * its draft, and this is what makes it the version an automation placing it can move to. Core refuses
 * it with the reasons the detail lists (`saveBlocks`). The first save of an action made on the spot
 * finishes its creation (`AMB-D-1005`); an empty one is refused, so it stays being created. It goes past
 * `told`, as `saveAutomation` does.
 */
export async function saveAutomationAction(id: number): Promise<void> {
  if (!inTauri()) return;
  return invokeAck("automation_action_save", { id });
}

/**
 * **Throw away what is written inside the action since its newest saved version.** Every row goes back
 * under the id it was saved with (`AMB-D-961`). Core refuses it for an action nobody has saved. There
 * is no undo, so the screen asks first.
 */
export async function discardAutomationAction(id: number): Promise<void> {
  if (!inTauri()) return;
  return invokeAck("automation_action_discard", { id });
}

/**
 * Rename a library action, rewrite what it is for, or say whether it takes one run at a time. These
 * are all that is the action's own: the prompt and the flags belong to its steps
 * (`editAutomationStep`), and who carries each step out to where the action is placed
 * (`chooseAutomationAgent`).
 *
 * **Every picture standing on this action reads the new name at once**, a placement pointing at it
 * by key — which is what a library is for. The note reaches no launch (`AMB-D-952`). One run at a
 * time goes into the draft, and reaches a placement once the action is saved.
 */
export async function editAutomationAction(
  id: number,
  patch: { name?: string; note?: string; oneAtATime?: boolean },
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_action_edit", {
    id,
    name: patch.name ?? null,
    note: patch.note ?? null,
    oneAtATime: patch.oneAtATime ?? null,
  });
}

/**
 * **Take one action off a picture**, with the answers written on it and every line naming it. The
 * action itself stays in the library: the library outlives any one picture.
 */
export async function removeAutomationPlacement(id: number): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_placement_remove", { id });
}

/** What a way out is said to do: open a placement, close the task, or stop the run. */
/** Which picture a line is drawn on: an automation's boxes are placements, an action's are steps. */
export type Picture = "automation" | "action";

export type EdgeEnds = AutomationEdgeDto["ends"];

/**
 * **Say what happens after one box leaves through one way out** — a placement on an automation, a
 * step inside an action, as `picture` says (`AMB-D-949`).
 *
 * One way out decides one thing, so a second edge on the same one is refused rather than leaving the
 * run to pick between them — which is why the panels edit the edge already there instead of drawing
 * another (`editAutomationEdge`).
 *
 * A new `go` edge is born with the limit core's callers give the silence; nothing is passed here, and
 * the number is then a field on the panel. An `exit` edge — a step inside an action leaving it — names
 * the way out of the action it returns to in `exitTo`.
 */
export async function addAutomationEdge(
  picture: Picture,
  from: { boxId: number; exitName: string },
  target: { ends: EdgeEnds; to?: number; exitTo?: string },
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_edge_add", {
    picture,
    fromId: from.boxId,
    exitName: from.exitName,
    ends: target.ends,
    toId: target.to ?? null,
    exitTo: target.exitTo ?? null,
  });
}

/**
 * **Change where an edge goes, or how often it may be taken.** Only what is passed is written.
 *
 * `maxTimes` takes `null` to mean "no limit", as against not being passed, which leaves it alone.
 * The way out it hangs on is not a field: that pair is what the edge is, so moving it to another way
 * out is a remove and an add.
 */
export async function editAutomationEdge(
  id: number,
  patch: { ends?: EdgeEnds; to?: number; exitTo?: string; maxTimes?: number | null },
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_edge_edit", {
    id,
    ends: patch.ends ?? null,
    toId: patch.to ?? null,
    exitTo: patch.exitTo ?? null,
    maxTimes: patch.maxTimes ?? null,
    clearMaxTimes: patch.maxTimes === null,
  });
}

/**
 * **Take away what a way out said it did.** The way out then says nothing: the error one stops the
 * run and calls a person, and any other leaves a run that takes it with nowhere to go — which the
 * launch check names.
 */
export async function removeAutomationEdge(id: number): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_edge_remove", { id });
}

/** One automation's whole definition, or nothing where that id names none. */
export async function fetchAutomation(id: number): Promise<AutomationDetailDto | null> {
  if (!inTauri()) return null;
  return invoke<AutomationDetailDto | null>("automation_detail", { id });
}

/** Subscribing read of one automation's definition. */
export function useAutomation(id: number | null): AutomationDetailDto | null {
  const { data } = useQuery<AutomationDetailDto | null>(
    ["automation", id ?? null],
    () => (id === null ? Promise.resolve(null) : fetchAutomation(id)),
  );
  return data ?? null;
}

/** One library action's whole definition, or nothing where that id names none. */
export async function fetchAutomationAction(
  id: number,
): Promise<AutomationActionDetailDto | null> {
  if (!inTauri()) return null;
  return invoke<AutomationActionDetailDto | null>("automation_action_detail", { id });
}

/** Subscribing read of one library action's definition. */
export function useAutomationAction(id: number | null): AutomationActionDetailDto | null {
  const { data } = useQuery<AutomationActionDetailDto | null>(
    ["automationAction", id ?? null],
    () => (id === null ? Promise.resolve(null) : fetchAutomationAction(id)),
  );
  return data ?? null;
}

/**
 * **The program a script step runs** (`AMB-D-1016`), as a screen writes it. `timeoutMinutes` left out
 * is core's default. Whether the program is a full path and the timeout is in range is core's to say.
 */
export type StepScript = { program: string; args: readonly string[]; timeoutMinutes?: number };

/** A script as the commands take it — three arguments, all `null` for a step an AI carries out. */
function scriptArgs(script: StepScript | undefined) {
  return {
    program: script?.program ?? null,
    args: script === undefined ? null : [...script.args],
    timeoutMinutes: script?.timeoutMinutes ?? null,
  };
}

/**
 * **Add a step to an action**, with the ways out and the inputs it is written with.
 *
 * It is the one way into an action whose picture is empty — every other way in is a line to put a
 * step on (`insertAutomationActionStep`). **An empty picture takes this step as its entry**, the
 * first box being the only one a run could open.
 */
export async function addAutomationStep(
  actionId: number,
  step: {
    name: string;
    prompt: string;
    interactive?: boolean;
    script?: StepScript;
    exits?: readonly string[];
    inputs?: readonly { name: string; kind: string; required: boolean }[];
  },
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_step_add", {
    actionId,
    name: step.name,
    prompt: step.prompt,
    interactive: step.interactive ?? false,
    ...scriptArgs(step.script),
    exits: [...(step.exits ?? [])],
    inputs: (step.inputs ?? []).map((one) => [one.name, one.kind, one.required]),
  });
}

/**
 * **Put a step in on a line inside an action.** The way out that was pressed comes to point at the
 * new step, and the new step goes on to whatever that way out used to reach — one act.
 *
 * A step inside an action always carries its own prompt: an action places no actions (`AMB-D-949`),
 * so there is nothing to pick out of the library here.
 */
export async function insertAutomationActionStep(
  edgeId: number,
  step: {
    name: string;
    prompt: string;
    interactive?: boolean;
    script?: StepScript;
    exits?: readonly string[];
    inputs?: readonly { name: string; kind: string; required: boolean }[];
  },
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_action_step_insert", {
    edgeId,
    name: step.name,
    prompt: step.prompt,
    interactive: step.interactive ?? false,
    ...scriptArgs(step.script),
    exits: [...(step.exits ?? [])],
    inputs: (step.inputs ?? []).map((one) => [one.name, one.kind, one.required]),
  });
}

/**
 * **Put a step on after a way out that says nothing yet, inside an action.** The way out comes to
 * point at the new step, and the new step's own ways out are left saying nothing — what
 * `insertAutomationActionStep` does for a way out with no line to press (`AMB-D-1003`).
 */
export async function insertAutomationActionStepAtExit(
  from: { boxId: number; exitName: string | null },
  step: {
    name: string;
    prompt: string;
    interactive?: boolean;
    script?: StepScript;
    exits?: readonly string[];
    inputs?: readonly { name: string; kind: string; required: boolean }[];
  },
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_action_step_insert_at_exit", {
    fromId: from.boxId,
    exitName: from.exitName,
    name: step.name,
    prompt: step.prompt,
    interactive: step.interactive ?? false,
    ...scriptArgs(step.script),
    exits: [...(step.exits ?? [])],
    inputs: (step.inputs ?? []).map((one) => [one.name, one.kind, one.required]),
  });
}

/**
 * **Take a step out of its action**, with what it declared and every line naming it.
 *
 * Losing the entry clears it rather than being refused — an action under construction has to be able
 * to lose any step, and one left without an entry is what the launch check names.
 */
export async function removeAutomationStep(id: number): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_step_remove", { id });
}

/** **Name the step a placement of this action opens first**, or clear it with `null`. */
export async function setAutomationActionEntry(
  actionId: number,
  step: number | null,
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_action_entry_set", { actionId, step });
}

/**
 * **Change the step one library action opens.** Only what is passed is written, and the answer comes
 * back as an ack, so the definition and the launch check are both re-read (`./mutations`).
 *
 * The fields are the step's: a prompt and the flags are the terminal's, and an action holds
 * the steps. Writing one reaches every placement of that action, which is what the library is for.
 * Who carries the step out is not among them — that is chosen where the action is placed
 * (`chooseAutomationAgent`, `AMB-D-960`).
 *
 * `workDir` takes `null` to mean a step that names no folder, as against not being passed, which
 * leaves it alone. `script` is the same: `null` makes the step one an AI carries out, and a script is
 * written whole. `cleanRoom` switches an AI's step into a clean room or out of one.
 */
export async function editAutomationStep(
  id: number,
  patch: {
    name?: string;
    prompt?: string;
    interactive?: boolean;
    workDir?: string | null;
    reportToTask?: boolean;
    history?: boolean;
    taskNotes?: boolean;
    taskDecisions?: boolean;
    taskComments?: boolean;
    script?: StepScript | null;
    cleanRoom?: boolean;
  },
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_step_edit", {
    id,
    name: patch.name ?? null,
    prompt: patch.prompt ?? null,
    interactive: patch.interactive ?? null,
    workDir: patch.workDir ?? null,
    clearWorkDir: patch.workDir === null,
    reportToTask: patch.reportToTask ?? null,
    history: patch.history ?? null,
    taskNotes: patch.taskNotes ?? null,
    taskDecisions: patch.taskDecisions ?? null,
    taskComments: patch.taskComments ?? null,
    ...scriptArgs(patch.script ?? undefined),
    clearScript: patch.script === null,
    cleanRoom: patch.cleanRoom ?? null,
  });
}

/**
 * **Hand a step one more file to read**, at the bottom of its list. The path is relative to the
 * step's working folder; core says whether it is one it takes.
 */
export async function addAutomationStepFile(
  stepId: number,
  file: { name: string; path: string },
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_step_file_add", { stepId, ...file });
}

/**
 * **Change a file a step reads.** Only what is passed is written; a `roomPath` of `null` takes the
 * path inside the clean room away.
 */
export async function editAutomationStepFile(
  id: number,
  patch: { name?: string; path?: string; roomPath?: string | null },
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_step_file_edit", {
    id,
    name: patch.name ?? null,
    path: patch.path ?? null,
    roomPath: patch.roomPath ?? null,
    clearRoomPath: patch.roomPath === null ? true : null,
  });
}

/** **Stop handing a step a file to read.** */
export async function removeAutomationStepFile(id: number): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_step_file_remove", { id });
}

/**
 * **Answer one setting on one placement**, or leave it unanswered with `null`.
 *
 * The answer is already in the shape its kind takes — the screen's control built it
 * (`../screens/automationCfg`) — and travels as the JSON text core keeps.
 */
export async function answerAutomationCfg(
  placementId: number,
  name: string,
  value: string | null,
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_cfg_answer", { placementId, name, value });
}

/**
 * **Move a placement onto another saved version of its action** (`AMB-D-1000`) — Amenbo never moves
 * it by itself. A built-in's placement is refused.
 */
export async function setAutomationPlacementVersion(placementId: number, version: number): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_placement_version_set", { placementId, version });
}

/**
 * **Choose who carries one step out at one placement** — the agent, and the model where one is
 * named (`null` is the agent's own default) — or, with `agent` `null`, leave nobody chosen
 * (`AMB-D-960`). The same action placed on two pictures is chosen for apart, step by step.
 */
export async function chooseAutomationAgent(
  placementId: number,
  stepId: number,
  agent: string | null,
  model: string | null,
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_placement_step_set", { placementId, stepId, agent, model });
}

/**
 * **Define a role in an automation**, after the roles already there. Like every other write on the
 * definition it goes to the draft, and the role is in the version the next save makes.
 */
export async function addAutomationRole(automationId: number, name: string): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_role_add", { automationId, name });
}

/**
 * **Give a role that starts nowhere its start: the built-in that takes a task** (`AMB-D-1123`). Each
 * role takes from its own waiting tasks, so that one built-in is the only start a role has. It is put
 * on the picture and made the role's start in one write, and answers with the placement put on, for
 * the picture to mark. A role that already starts somewhere is refused by core.
 */
export async function startAutomationRoleAtTakeTask(roleId: number): Promise<number[]> {
  if (!inTauri()) return [];
  const ack = await forAck("automation_role_start_take_task", { id: roleId });
  return ack.placements;
}

/**
 * **Give a role started by a trigger its start: an action off the shelf** (`AMB-D-1127`). It is put on
 * the picture and made the role's start in one write. The built-in that takes a task is no start for
 * such a role (`AMB-D-1132`), and core refuses it, a role started by a task, and one that already
 * starts somewhere.
 */
export async function startAutomationRoleAt(roleId: number, actionId: number): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_role_start_at", { id: roleId, action: actionId });
}

/**
 * `startAutomationRoleAt` for a built-in, named by its key — its library action written on the way.
 * `axis` as for `insertAutomationBuiltin`.
 */
export async function startAutomationRoleAtBuiltin(
  roleId: number,
  key: string,
  axis: number | null = null,
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_role_start_at_builtin", { id: roleId, key, axis });
}

/**
 * **Make an empty action and give a role started by a trigger its start there**, and answer with the
 * action's id — `startAutomationRoleAt` for an action made on the spot. `null` outside Tauri.
 */
export async function makeAutomationRoleStart(
  roleId: number,
  name: string,
  shelf: ActionShelf,
): Promise<Made | null> {
  if (!inTauri()) return null;
  return made(await forAck("automation_role_start_new", { id: roleId, name, shelf }));
}

/**
 * **Rename a role, set how many it has, how its round starts, give it a new icon seed, or choose the
 * agent and model its steps fall back to** where a step chose none (`AMB-D-960`). `icon` / `agent` /
 * `model` take `null` to clear; clearing the agent clears the model with it, and a model is only named
 * beside an agent. A headcount outside 1 to the cap (`AutomationDetailDto.maxHeadcount`) is refused by
 * core. Changing how the round starts takes away where it starts (`AMB-D-1142`), and a role failed
 * rounds are filed to is not made to start by a trigger — core's refusal.
 */
export async function editAutomationRole(
  id: number,
  patch: {
    name?: string;
    headcount?: number;
    startsBy?: AutomationRoleDto["startsBy"];
    icon?: string | null;
    agent?: string | null;
    model?: string | null;
  },
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_role_edit", {
    id,
    name: patch.name ?? null,
    headcount: patch.headcount ?? null,
    startsBy: patch.startsBy ?? null,
    icon: patch.icon ?? null,
    clearIcon: patch.icon === null,
    agent: patch.agent ?? null,
    clearAgent: patch.agent === null,
    model: patch.model ?? null,
    clearModel: patch.model === null,
  });
}

/** **Take a role out of its automation.** Its placements stay on the picture. */
export async function removeAutomationRole(id: number): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_role_remove", { id });
}

/** Which of the two declares a way out or an input: the library action, or one step inside it. */
export type Declarer = "action" | "step";

/**
 * **Declare another way out** — of a library action, or of one step inside it.
 *
 * Both are born carrying the done way out (core's `DONE_EXIT`) and the error one, so this is for
 * the third and every one after it. `*` is refused as a name — every declarer is read as carrying
 * that one already.
 *
 * The declaration families below name a row by **the owner and the name**, the way the panels hold
 * it: a setting and an input have no id on screen, a setting's declaration and each placement's
 * answer being folded into the one row a screen draws.
 */
export async function declareAutomationExit(
  owner: Declarer,
  ownerId: number,
  name: string,
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_exit_declare", { owner, ownerId, name });
}

/**
 * **Rename one way out.** A way out keeps a name, so there is no renaming it to nothing — core refuses
 * it.
 *
 * **Every edge and every wire on it stays on it.** Core keys them by the way out's row, not its name.
 */
export async function renameAutomationExit(
  owner: Declarer,
  ownerId: number,
  from: string,
  to: string,
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_exit_rename", { owner, ownerId, from, to });
}

/** **Take one way out away**, with the outputs declared on it. The error one is refused. */
export async function removeAutomationExit(
  owner: Declarer,
  ownerId: number,
  name: string,
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_exit_remove", { owner, ownerId, name });
}

/**
 * **Declare a setting on this action** — the name it is answered under, the kind of answer it takes,
 * and whether it has to be answered. `options` is the choice list and belongs to `choice` alone. Each
 * placement of the action answers it on a row of its own.
 */
export async function declareAutomationCfg(
  actionId: number,
  decl: { name: string; kind: CfgKind; required?: boolean; options?: string },
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_cfg_declare", {
    actionId,
    name: decl.name,
    kind: decl.kind,
    required: decl.required ?? false,
    options: decl.options ?? null,
  });
}

/**
 * **Change a setting's declaration.** `name` names the row and `patch.name` is what it becomes; only
 * what is passed is written.
 *
 * `options` takes `null` to mean "no choice list", as against not being passed, which leaves it
 * alone. **Moving a `choice` to another kind has to clear it in the same call**: a choice list on a
 * kind that would never show it is refused.
 */
export async function editAutomationCfg(
  actionId: number,
  name: string,
  patch: { name?: string; kind?: CfgKind; required?: boolean; options?: string | null },
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_cfg_edit", {
    actionId,
    name,
    rename: patch.name ?? null,
    kind: patch.kind ?? null,
    required: patch.required ?? null,
    options: patch.options ?? null,
    clearOptions: patch.options === null,
  });
}

/** **Take a setting away**, leaving the answers written for it on the placements. */
export async function removeAutomationCfg(actionId: number, name: string): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_cfg_remove", { actionId, name });
}

/**
 * **Declare an input on this action** — what it takes in, and whether a run may open a placement of
 * it with nothing reaching that input. An output belongs to the way out that produced it and is not
 * declared here.
 */
export async function declareAutomationInput(
  owner: Declarer,
  ownerId: number,
  decl: { name: string; kind: AutomationPortDto["kind"]; required?: boolean },
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_input_declare", {
    owner,
    ownerId,
    name: decl.name,
    kind: decl.kind,
    required: decl.required ?? false,
  });
}

/**
 * **Change an input's declaration.** Renaming parts every wire that named the old name, for
 * `renameAutomationExit`'s reason. A `roomPath` of `null` takes the path inside the clean room away.
 */
export async function editAutomationInput(
  owner: Declarer,
  ownerId: number,
  name: string,
  patch: {
    name?: string;
    kind?: AutomationPortDto["kind"];
    required?: boolean;
    roomPath?: string | null;
  },
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_input_edit", {
    owner,
    ownerId,
    name,
    rename: patch.name ?? null,
    kind: patch.kind ?? null,
    required: patch.required ?? null,
    roomPath: patch.roomPath ?? null,
    clearRoomPath: patch.roomPath === null ? true : null,
  });
}

/**
 * **Take an input away**, with the wires inside its action that fed it. An automation's wires into it
 * stay: the version a placement points at still declares it.
 */
export async function removeAutomationInput(
  owner: Declarer,
  ownerId: number,
  name: string,
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_input_remove", { owner, ownerId, name });
}

/**
 * **Say what fills one of a box's inputs.** Naming the same input twice answers the wire already
 * there rather than drawing a second one, so the control sends what was picked without first taking
 * the old one away.
 */
export async function setAutomationWire(
  picture: Picture,
  from: { boxId: number; exitName?: string; portName: string },
  to: { boxId: number; portName: string },
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_wire_set", {
    picture,
    fromId: from.boxId,
    fromExitName: from.exitName ?? null,
    fromPortName: from.portName,
    toId: to.boxId,
    toPortName: to.portName,
  });
}

/** Which library an action made at a picture lands in — this machine's, or this project's. */
export type ActionShelf = "device" | "project";

/**
 * **Put a library action in on a line.** The way out that was pressed comes to point at the new
 * spot, and the new spot goes on to whatever that way out used to reach — one act, one transaction.
 * It is what the library in the build screen's panel places. It answers with what core put on beside
 * it for the reader — the built-in that closes a filed task (`AMB-T-5797`).
 */
export async function insertAutomationAction(edgeId: number, actionId: number): Promise<number[]> {
  if (!inTauri()) return [];
  const ack = await forAck("automation_step_insert", { edgeId, action: actionId });
  return ack.placements;
}

/**
 * An action made on the spot and put on: its id, for the screen to go and build it, and the
 * placements put on beside it for the reader — the built-in that closes a filed task (`AMB-T-5797`).
 */
export type Made = { action: number; placed: number[] };

function made(ack: { actions: number[]; placements: number[] }): Made | null {
  const action = ack.actions[0];
  return action === undefined ? null : { action, placed: ack.placements };
}

/**
 * **Make an empty action and put it in on the line pressed**, and answer with the action's id, for
 * the screen to go and build it (`AMB-D-956`). A role's round starts at the built-in that takes a
 * task (`startAutomationRoleAtTakeTask`), so there is no line-less road here.
 *
 * It takes a name and a library and nothing else: the inside of an action is its steps, written on
 * the action's own screen. Until one is, the launch check names the action as empty. `null` outside
 * Tauri, where the browser mock holds no automations.
 */
export async function makeAutomationAction(
  edgeId: number,
  name: string,
  shelf: ActionShelf,
): Promise<Made | null> {
  if (!inTauri()) return null;
  return made(await forAck("automation_placement_insert_new", { edgeId, name, shelf }));
}

/**
 * **Put a library action on after a way out that says nothing yet.** The way out comes to point at
 * the new spot, and the new spot's own ways out are left saying nothing — what
 * `insertAutomationAction` does for a way out with no line to press (`AMB-D-1003`), and answering as
 * that one does.
 */
export async function insertAutomationActionAtExit(
  from: { boxId: number; exitName: string | null },
  actionId: number,
): Promise<number[]> {
  if (!inTauri()) return [];
  const ack = await forAck("automation_step_insert_at_exit", {
    fromId: from.boxId,
    exitName: from.exitName,
    action: actionId,
  });
  return ack.placements;
}

/**
 * **Make an empty action and put it on after a way out that says nothing yet**, and answer with the
 * action's id — `makeAutomationAction` for a way out with no line to press. `null` outside Tauri.
 */
export async function makeAutomationActionAtExit(
  from: { boxId: number; exitName: string | null },
  name: string,
  shelf: ActionShelf,
): Promise<Made | null> {
  if (!inTauri()) return null;
  return made(
    await forAck("automation_placement_insert_new_at_exit", {
      fromId: from.boxId,
      exitName: from.exitName,
      name,
      shelf,
    }),
  );
}

/** **Declare what a way out hands on.** It belongs to the way out, not to the step. */
export async function addAutomationOutput(
  exitId: number,
  port: { name: string; kind: string; required: boolean },
): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_output_add", { exitId, ...port });
}

/**
 * **Change where a clean room step's file output is copied to, the extension it is named with, where
 * it is written inside the room, and the file of the room it rewrites in place** (`AMB-D-1245`).
 * `null` takes one away; one left out stays as it is. An output that rewrites a file says no room path
 * of its own, so naming one takes the room path away in the same call.
 */
export async function editAutomationOutput(
  exitId: number,
  name: string,
  patch: {
    placeAt?: string | null;
    ext?: string | null;
    roomPath?: string | null;
    rewrites?: AutomationRewriteDto | null;
  },
): Promise<void> {
  if (!inTauri()) return;
  const rewrites = patch.rewrites ?? undefined;
  return ack("automation_output_edit", {
    exitId,
    name,
    placeAt: patch.placeAt ?? null,
    clearPlaceAt: patch.placeAt === null ? true : null,
    ext: patch.ext ?? null,
    clearExt: patch.ext === null ? true : null,
    roomPath: patch.roomPath ?? null,
    clearRoomPath: patch.roomPath === null || rewrites !== undefined ? true : null,
    rewrites: rewrites?.kind === "input" ? rewrites.name : null,
    rewritesFile: rewrites?.kind === "file" ? rewrites.name : null,
    clearRewrites: patch.rewrites === null ? true : null,
  });
}

/** An MCP server as a screen writes it: the arguments and the tools one to an entry. */
export type StepMcp = { name: string; command: string; args: string[]; tools: string[] };

/** **Hand a clean room step an MCP server.** No tool named lets the agent use them all. */
export async function addAutomationStepMcp(stepId: number, server: StepMcp): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_step_mcp_add", { stepId, ...server });
}

/** **Change an MCP server a step is handed.** Only what is given is written. */
export async function editAutomationStepMcp(id: number, patch: Partial<StepMcp>): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_step_mcp_edit", {
    id,
    name: patch.name ?? null,
    command: patch.command ?? null,
    args: patch.args ?? null,
    tools: patch.tools ?? null,
  });
}

/** **Stop handing a step an MCP server.** */
export async function removeAutomationStepMcp(id: number): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_step_mcp_remove", { id });
}

/** **Take a wire away**, leaving the input it fed with nothing reaching it. */
export async function clearAutomationWire(id: number): Promise<void> {
  if (!inTauri()) return;
  return ack("automation_wire_clear", { id });
}

/**
 * Whether this automation could be started, and what is in the way.
 *
 * `folders` are the project's bound folders: whether an agent is installed is asked of the machine
 * the way the empty frame asks it, over the folders this project actually works in
 * (`crate::wake::wake_choices`). **An answer that never came goes on as `null`, not as an empty
 * list** — no step is then judged on its agent at all, because telling a reader to install what they
 * already have is worse than saying nothing about it (`AMB-D-792`).
 */
export async function fetchLaunchCheck(
  id: number,
  projectId: number,
  folders: readonly string[],
): Promise<AutomationLaunchCheckDto | null> {
  if (!inTauri()) return null;
  const agents = await startableAgents(projectId, folders);
  return invoke<AutomationLaunchCheckDto>("automation_launch_check", { id, agents });
}

/**
 * The agent ids this machine can start, over the folders this project works in, or `null` where the
 * probe did not answer.
 *
 * The check asks it and so does the press, and both have to ask the same question: a list that said
 * one thing while a screen was drawn and another when the button was pressed would refuse a launch
 * the screen had just called ready.
 */
async function startableAgents(
  projectId: number,
  folders: readonly string[],
): Promise<string[] | null> {
  return invoke<WakeDto>("wake_choices", { project: projectId, folders: [...folders] })
    .then((wake) => wake.candidates.filter((one) => one.installed).map((one) => one.id))
    .catch(() => null);
}

/**
 * What a test run is handed to walk from, as the test run takes it. Empty is nothing handed.
 *
 * A launch is handed nothing: work reaches a run as a task filed under a role, by a person or a
 * trigger, and the launch only opens the run (`AMB-D-1123`).
 */
export type Handed = {
  title: string;
  notes: string;
  /** (axis, value) by name, one per axis. */
  classification: readonly (readonly [string, string])[];
};

export const NOTHING_HANDED: Handed = { title: "", notes: "", classification: [] };

/**
 * **Start a run of this automation.** Answers the run's id.
 *
 * `workspaceOpen` is this side's to answer and is passed rather than worked out by the host: the
 * workspace is a face of this window in one shape of the app and a window of its own in the other
 * (`AMB-D-753`). Core refuses a launch with it closed, last of the three refusals, and the sentence
 * it raises is what the screen puts in front of the reader.
 *
 * It returns no `WriteAck`. What a launch changes on screen is the pane the run's first step opens
 * in, which arrives as an event (`talk/automationStep`) rather than a query this side would
 * invalidate.
 */
export async function launchAutomation(
  id: number,
  projectId: number,
  folders: readonly string[],
  workspaceOpen: boolean,
): Promise<AutomationRunStartedDto | null> {
  if (!inTauri()) return null;
  const agents = await startableAgents(projectId, folders);
  return invoke<AutomationRunStartedDto>("automation_launch", { id, agents, workspaceOpen });
}

/**
 * **Walk this automation through as a test run** (`amenbo_core::ops::automation_rehearse`): every
 * step opened on the road a run takes, with no agent started, no built-in carried out and nothing
 * kept. Answers every step it opened and how it ended; a launch the check would refuse is refused.
 *
 * It is handed a title, notes and a value per axis for the task it walks from, and the machine is
 * asked what it can start the way the launch asks it.
 */
export async function testRunAutomation(
  id: number,
  projectId: number,
  folders: readonly string[],
  handed: Handed = NOTHING_HANDED,
): Promise<AutomationTestRunDto | null> {
  if (!inTauri()) return null;
  const agents = await startableAgents(projectId, folders);
  return invoke<AutomationTestRunDto>("automation_test_run", {
    id,
    agents,
    title: handed.title === "" ? null : handed.title,
    notes: handed.notes === "" ? null : handed.notes,
    classification: handed.classification.length === 0 ? null : [...handed.classification],
  });
}

/**
 * **What the test run's dialog asks for** (`../components/LaunchHanding`), as core answers it for
 * this automation. A launch asks nothing (`AMB-D-1123`), so core answers nothing for every one, and
 * the dialog then only says so. `null` until it is answered; outside the app it is nothing.
 */
export function useLaunchAsks(id: number): AutomationLaunchAsksDto | null {
  const { data } = useQuery<AutomationLaunchAsksDto | null>(["automationLaunchAsks", id], () =>
    inTauri()
      ? invoke<AutomationLaunchAsksDto>("automation_launch_asks", { id })
      : Promise.resolve({ reads: "nothing", axes: [] }),
  );
  return data ?? null;
}

/** Subscribing read of the launch check for one automation. */
export function useLaunchCheck(
  id: number | null,
  projectId: number | null,
  folders: readonly string[],
): AutomationLaunchCheckDto | null {
  const { data } = useQuery<AutomationLaunchCheckDto | null>(
    ["automationLaunchCheck", id ?? null, projectId ?? null, [...folders].join("\n")],
    () =>
      id === null || projectId === null
        ? Promise.resolve(null)
        : fetchLaunchCheck(id, projectId, folders),
  );
  return data ?? null;
}

/**
 * **What is under way right now**, across every project — the rows of the "running" tab.
 *
 * It crosses projects because a terminal does, and this is the one place a reader sees everything
 * that is under way at once. A failure nobody has acknowledged stays in it too; what is over and
 * needs nobody is the "history" tab's (`fetchRunHistory`, `AMB-D-955`).
 */
export async function fetchLiveRuns(): Promise<AutomationRunCardDto[]> {
  if (!inTauri()) return [];
  return invoke<AutomationRunCardDto[]>("automation_running_page", {});
}

/** Subscribing read of the runs under way. Empty until the first answer lands. */
export function useLiveRuns(): AutomationRunCardDto[] {
  const { data } = useQuery<AutomationRunCardDto[]>(["automationRuns"], fetchLiveRuns);
  return data ?? [];
}

/**
 * **The runs the workspace's panes are drawing**, by id — what the row over each pane says the run's
 * state with (`../talk/nameplate`).
 *
 * Read by id rather than off `fetchLiveRuns`, because a pane outlives the run it draws: a completed or
 * canceled run leaves the "running" tab, and its pane is still up saying how it ended.
 */
export async function fetchRunCards(runs: readonly number[]): Promise<AutomationRunCardDto[]> {
  if (!inTauri() || runs.length === 0) return [];
  return invoke<AutomationRunCardDto[]>("automation_run_cards", { runIds: runs });
}

/**
 * **The run whose failed round the task `taskId` was filed as** — whatever it stands at, an
 * acknowledged failure on the "history" tab included (`AMB-D-955`). Null for a task no failed round
 * was filed as, and outside Tauri.
 */
export async function fetchRunOfIncident(taskId: number): Promise<AutomationRunCardDto | null> {
  if (!inTauri()) return null;
  return invoke<AutomationRunCardDto | null>("automation_run_of_incident", { taskId });
}

/**
 * Subscribing read of the run whose failed round a task was filed as. It sits under the running tab's
 * key, so a round failing — the moment the task is filed — reads it again. Null until the first
 * answer lands.
 */
export function useRunOfIncident(taskId: number): AutomationRunCardDto | null {
  const { data } = useQuery<AutomationRunCardDto | null>(
    ["automationRuns", "incident", taskId],
    () => fetchRunOfIncident(taskId),
  );
  return data ?? null;
}

/**
 * **What is keeping a run waiting** (`AMB-D-999`): the tasks the built-in it waits on could take but for
 * what stops them, counted by that. Null for a run that is not waiting, and outside Tauri.
 */
export async function fetchHeldBack(run: number): Promise<AutomationHeldBackDto | null> {
  if (!inTauri()) return null;
  return invoke<AutomationHeldBackDto | null>("automation_run_held_back", { runId: run });
}

/**
 * Subscribing read of what keeps a run waiting — read as the wait begins, and again whenever the store
 * changes under it (`core/query`'s `heldBack`), never on the watch's once-a-second look. Null while
 * there is nothing to say, or no run.
 */
export function useHeldBack(run: number | null): AutomationHeldBackDto | null {
  const { data } = useQuery<AutomationHeldBackDto | null>(
    ["heldBack", run],
    () => (run === null ? Promise.resolve(null) : fetchHeldBack(run)),
  );
  return data ?? null;
}

/**
 * Subscribing read of the runs named. It sits under the running tab's key, so a run moving — a step
 * opened, a way out taken, the run ending — reads them again. Empty until the first answer lands.
 */
export function useRunCards(runs: readonly number[]): AutomationRunCardDto[] {
  const { data } = useQuery<AutomationRunCardDto[]>(
    ["automationRuns", "panes", runs.join(",")],
    () => fetchRunCards(runs),
  );
  return data ?? [];
}

/**
 * **One launch as its pane draws it, read at once** — where the launch stands, and for every role its
 * headcount beside the definition's, how many are under way and still to go, whether it is held, the
 * runs in its seats, and its tasks waiting to be taken with the first three of them — and the launch's
 * failed rounds that were filed as a task, newest first. Null outside Tauri.
 */
export async function fetchLaunchState(launchId: number): Promise<AutomationLaunchStateDto | null> {
  if (!inTauri()) return null;
  return invoke<AutomationLaunchStateDto>("automation_launch_state", { launchId });
}

/**
 * **The launches that have not ended** — running or paused — across every project, oldest first, each
 * with the project its pane stands in (`AMB-D-1154`). A launch waiting for a task with no run is among
 * them. Empty outside Tauri.
 */
export async function fetchLiveLaunches(): Promise<AutomationLiveLaunchDto[]> {
  if (!inTauri()) return [];
  return invoke<AutomationLiveLaunchDto[]>("automation_launches_live", {});
}

/**
 * The one read {@link useLaunchState} and {@link useLaunchGone} share: one key, so one fetch. A pane off the
 * screen does not read its launch again until it is back on it (`./visible`): every pane stays mounted, and
 * reading each of them on every write costs more the more launches are going.
 */
function useLaunchQuery(launchId: number | null) {
  return useQuery<AutomationLaunchStateDto | null>(
    ["launchState", launchId],
    () => (launchId === null ? Promise.resolve(null) : fetchLaunchState(launchId)),
    { visible: useVisible() },
  );
}

/**
 * Subscribing read of one launch. It is read again when a run of it moves or a role's headcount changes
 * (`automationRuns`), when a task waiting for a role turns up or is taken (`tasks`), and when a role is
 * renamed (`automations`) (`core/query`'s `launchState`) — all of it while the pane is on the screen. Null
 * until the first answer lands and for no launch.
 *
 * **A launch that is gone reads as ended** ({@link launchOver}), off the last answer it gave: its pane may
 * have been off the screen as it ended, and then hears only that it is no more. One that never gave an
 * answer is null ({@link useLaunchGone}).
 */
export function useLaunchState(launchId: number | null): AutomationLaunchStateDto | null {
  const { data, error } = useLaunchQuery(launchId);
  const last = data ?? null;
  const gone = isErr(error, "not_found");
  return useMemo(() => (gone && last !== null ? launchOver(last) : last), [gone, last]);
}

/**
 * The launch `last` once nothing of it is left: ended, with no run in a seat, nothing waiting for a role
 * and nothing that needs a person's hand. Its name and its roles are kept, which its pane still draws.
 */
function launchOver(last: AutomationLaunchStateDto): AutomationLaunchStateDto {
  return {
    ...last,
    status: "ended",
    underWay: 0,
    attention: [],
    roles: last.roles.map((role) => ({
      ...role,
      headcount: role.defined,
      underWay: 0,
      toLetGo: 0,
      held: false,
      runs: [],
      waiting: 0,
      firstWaiting: [],
      heldBack: undefined,
      awaitsPerson: undefined,
      atRunLimit: false,
    })),
  };
}

/**
 * Whether the launch is gone: core answers its read with `not_found` (`AMB-D-986`). This is what tells
 * a launch that is no more from one whose first answer has not landed — {@link useLaunchState} is null
 * for both where the launch never gave an answer.
 */
export function useLaunchGone(launchId: number | null): boolean {
  return isErr(useLaunchQuery(launchId).error, "not_found");
}

/**
 * **How a paused launch's seats stand** (`AMB-D-1019`) — the pane header's "Paused: n / m seats stopped".
 * A seat is a run in one of its roles that is `running` or `paused`. It is stopped where it works no
 * task: paused, or standing before a built-in waiting for something to turn up. One still working its
 * task stops once that task is over. Null for a launch that is not paused.
 */
export function launchPause(state: AutomationLaunchStateDto): { stopped: number; seats: number } | null {
  if (state.status !== "paused") return null;
  const seats = state.roles.flatMap((role) => role.runs.filter((run) => run.status === "running" || run.status === "paused"));
  const working = seats.filter((run) => run.status === "running" && !run.waiting).length;
  return { stopped: seats.length - working, seats: seats.length };
}

/**
 * **Whether a role of a launch takes no new task** — stopped on its own (`held`), or the whole launch
 * paused from the pane header: either way its seats finish the task they are on and take no new one.
 */
export function roleHeld(
  state: AutomationLaunchStateDto,
  role: AutomationLaunchStateDto["roles"][number],
): boolean {
  return role.held || state.status === "paused";
}

/** The one ending the "history" tab can be narrowed to, or all three. */
export type RunHistoryFilter = "all" | "completed" | "failed" | "canceled";

/**
 * **One page of the "history" tab** — completed, canceled, and acknowledged failures, newest first,
 * of one project or, for `null`, of every project (`AMB-D-955`, `AMB-D-954`). `page` counts from 0.
 *
 * A page at a time because the history only grows: the screen holds one page and no more, and the
 * answer says how many runs the whole narrowing holds so the pager can count its pages.
 */
export async function fetchRunHistory(
  filter: RunHistoryFilter,
  projectId: number | null,
  page: number,
): Promise<AutomationRunHistoryDto> {
  if (!inTauri()) return { runs: [], total: 0, pageSize: 20, byEnding: { completed: 0, failed: 0, canceled: 0 } };
  return invoke<AutomationRunHistoryDto>("automation_history_page", {
    only: filter === "all" ? null : filter,
    projectId,
    page,
  });
}

/**
 * Subscribing read of one page of the history. It sits under the same key as the running tab's, so
 * a run ending — which moves a row from one tab to the other — refreshes both.
 */
export function useRunHistory(
  filter: RunHistoryFilter,
  projectId: number | null,
  page: number,
): AutomationRunHistoryDto | null {
  const { data } = useQuery<AutomationRunHistoryDto>(
    ["automationRuns", "history", filter, projectId, page],
    () => fetchRunHistory(filter, projectId, page),
  );
  return data ?? null;
}

/**
 * **Say a failed run has been seen** — pressed on its row of the "running" tab, which it then leaves
 * for the "history" tab (`amenbo_core::ops::automation_stop::acknowledge`). It acks, for
 * `forceCancelRun`'s reason.
 */
export async function acknowledgeRun(run: number): Promise<void> {
  if (!inTauri()) return;
  return invokeAck("automation_run_acknowledge", { runId: run });
}

/**
 * **Force-cancel a run** — stop it now, whatever its step is in the middle of (`AMB-D-1002`). It asks
 * first, saying what may be left behind: an agent cut off mid-edit leaves its changes, and the
 * worktree it was working in, where they were.
 *
 * The cleanup is core's and is the same one every other stop goes through: the task the run reserved
 * goes to `todo`, and a line on that task says the run is not coming back
 * (`amenbo_core::ops::automation_stop`).
 *
 * **It acks**, with the runs and the tasks: what it moves is a run, a task and a comment, and the
 * change feed every screen follows can reach this window tens of seconds after the press (it rides on
 * the file watcher). The pane pressed is redrawn on the ack instead, the moment the press lands.
 *
 * Answers whether this press was the one that stopped it: a run that had already finished, or a
 * person who said no, is `false` and not a refusal. A press that stopped nothing acks all the same.
 */
export async function forceCancelRun(run: number): Promise<boolean> {
  if (!inTauri()) return false;
  const labels = { ok: t("auto.run.forceCancel"), cancel: t("auto.run.keepRunning") };
  if (!(await confirmDialog(t("auto.run.forceCancelConfirm"), labels))) return false;
  const answer = await invokeForAck<WriteAck & { stopped: boolean }>("automation_run_stop", { runId: run });
  return answer.stopped;
}

/**
 * **Cancel a paused run** (`AMB-D-1002`). Nothing is under way in it, so it ends on the spot and
 * asks nothing (`amenbo_core::ops::automation_stop::cancel`). Refused for a run that is not paused —
 * the row pressed was drawn from a picture that has since moved. It acks, for `forceCancelRun`'s
 * reason.
 */
export async function cancelRun(run: number): Promise<void> {
  if (!inTauri()) return;
  return invokeAck("automation_run_cancel", { runId: run });
}

/**
 * **Ask a run to pause** — pressed on a row of the "running" tab (`../screens/RunningTab`).
 *
 * An action under way is not cut in half, so the run goes on until the action it is in ends and
 * settles there (`AMB-D-1002`); a run with nothing under way pauses on the spot
 * (`amenbo_core::ops::automation_stop::pause`). It acks, for `forceCancelRun`'s reason.
 */
export async function pauseRun(run: number): Promise<void> {
  if (!inTauri()) return;
  return invokeAck("automation_run_pause", { runId: run });
}

/**
 * **Ask a run to pause before it takes its next task** (`AMB-D-1019`). A run whose round takes no
 * task is asked all the same and pauses where it comes back to where its round starts, and a run
 * waiting for one pauses on the spot
 * (`amenbo_core::ops::automation_stop::pause_run_before_next_task`). It acks, for
 * `forceCancelRun`'s reason.
 */
export async function pauseBeforeNextTask(run: number): Promise<void> {
  if (!inTauri()) return;
  return invokeAck("automation_pause_before_next_task", { runId: run });
}

/**
 * **Pick a paused run up again** — one paused at the end of an action from the way out its last step
 * left through, on the saved version it points at; one paused before its next task from its entry,
 * moved to the newest saved version (`AMB-D-1015`, `AMB-D-1219`). It opens a terminal on the spot
 * rather than waiting (`AMB-D-947`): a paused run already counts toward its automation's roles'
 * headcount, so picking it up is never refused for it.
 *
 * Refused for a run that is not paused, which is the answer a reader gets rather than nothing
 * happening: the row they pressed was drawn from a picture that has since moved.
 */
export async function resumeRun(run: number): Promise<void> {
  if (!inTauri()) return;
  return invokeAck("automation_run_resume", { runId: run });
}

/**
 * **Pause a launch before each of its runs takes its next task** — the pane header's press
 * (`AMB-D-1019`). Every role stops alike; a task under way is finished first
 * (`amenbo_core::ops::automation_stop::pause_launch_before_next_task`). It acks, for
 * `forceCancelRun`'s reason.
 */
export async function pauseLaunchBeforeNextTask(launch: number): Promise<void> {
  if (!inTauri()) return;
  return invokeAck("automation_launch_pause_before_next_task", { launchId: launch });
}

/**
 * **Pick a paused launch up again** — every run of it is picked up as `resumeRun` picks one up
 * (`amenbo_core::ops::automation_stop::resume_launch`). A role stopped on its own stays stopped.
 */
export async function resumeLaunch(launch: number): Promise<void> {
  if (!inTauri()) return;
  return invokeAck("automation_launch_resume", { launchId: launch });
}

/**
 * **Stop a launch now** — the force-cancel of every run of it still going
 * (`amenbo_core::ops::automation_stop::stop_launch`). It asks nothing here: whether the press asks first,
 * as `forceCancelRun` does, is the pane header's to decide.
 */
export async function stopLaunch(launch: number): Promise<void> {
  if (!inTauri()) return;
  return invokeAck("automation_launch_stop", { launchId: launch });
}

/**
 * **Stop a launch now, and switch off the triggers that lead to it** (`AMB-D-1275`) — {@link stopLaunch},
 * with its automation's enabled triggers switched off in the same write
 * (`amenbo_core::ops::automation_stop::stop_launch_and_its_triggers`). Without it the next trigger opens
 * a new launch, and a new pane, after the one just taken away.
 */
export async function stopLaunchAndTriggers(launch: number): Promise<void> {
  if (!inTauri()) return;
  return invokeAck("automation_launch_stop_with_triggers", { launchId: launch });
}

/**
 * **The enabled triggers that lead to a launch** — its automation's
 * (`amenbo_core::ops::automation_run::launch_triggers`): what {@link stopLaunchAndTriggers} switches
 * off, and what the question before a launch's pane goes counts. Empty outside Tauri.
 */
export async function fetchLaunchTriggers(launch: number): Promise<AutomationTriggerDto[]> {
  if (!inTauri()) return [];
  return invoke<AutomationTriggerDto[]>("automation_launch_triggers", { launchId: launch });
}

/**
 * **Change how many are in one role for this launch alone** — "Apply" beside the stepper in the role's
 * menu (`AMB-D-1123`). The definition is left as it is, and the launch goes back to it when it ends. A
 * raise is taken up at once; a cut lets seats go as their tasks end, and a raise while a cut is still to
 * come calls the cut off (`amenbo_core::ops::automation_run::launch_headcount_set`). Core refuses a headcount
 * outside 1 to the cap (`AMB-D-1124`), the cap being the launch state's `max_headcount`.
 */
export async function setLaunchHeadcount(launch: number, role: number, headcount: number): Promise<void> {
  if (!inTauri()) return;
  return invokeAck("automation_launch_headcount_set", { launchId: launch, roleId: role, headcount });
}

/**
 * **Put one role of this launch back at its definition's headcount**
 * (`amenbo_core::ops::automation_run::launch_headcount_reset`). The menu offers it only where the two
 * differ.
 */
export async function resetLaunchHeadcount(launch: number, role: number): Promise<void> {
  if (!inTauri()) return;
  return invokeAck("automation_launch_headcount_reset", { launchId: launch, roleId: role });
}

/**
 * **Change the most runs that go at once in this launch alone**, across its roles — `null` for no
 * limit (`AMB-D-1145`). The definition is left as it is, and the launch goes back to it when it ends. A
 * raise is taken up at once; a cut lets runs go as their tasks end
 * (`amenbo_core::ops::automation_run::launch_limit_set`). Core refuses a limit outside 1 to the cap, the
 * cap being the launch state's `maxRunLimit`.
 */
export async function setLaunchLimit(launch: number, limit: number | null): Promise<void> {
  if (!inTauri()) return;
  return invokeAck("automation_launch_limit_set", { launchId: launch, limit });
}

/**
 * **Put this launch back at its definition's run limit**
 * (`amenbo_core::ops::automation_run::launch_limit_reset`). The menu offers it only where the two differ.
 */
export async function resetLaunchLimit(launch: number): Promise<void> {
  if (!inTauri()) return;
  return invokeAck("automation_launch_limit_reset", { launchId: launch });
}

/**
 * **Change the ranking of this launch's roles alone** (`AMB-D-1267`) — whether it is on, and the order
 * (every role of the newest saved version by id, the top first), written in one go as the launch's menu
 * applies what it was set to (`amenbo_core::ops::automation_run::launch_priority_set`). The definition
 * is left as it is, and the next launch copies it again. Core refuses an order that leaves a role out or
 * names one twice.
 */
export async function setLaunchPriority(launch: number, on: boolean, roleIds: readonly number[]): Promise<void> {
  if (!inTauri()) return;
  return invokeAck("automation_launch_priority_set", { launchId: launch, on, roleIds });
}

/**
 * **Stop one role of a launch once its tasks under way are done** — the role menu's press. Its runs
 * finish the task they are on and take no new one; one waiting to take a task ends at once
 * (`amenbo_core::ops::automation_stop::hold_launch_role`). It is apart from the whole launch's pause
 * (`AMB-D-1019`), and refused while the launch is paused as a whole.
 */
export async function holdLaunchRole(launch: number, role: number): Promise<void> {
  if (!inTauri()) return;
  return invokeAck("automation_launch_role_hold", { launchId: launch, roleId: role });
}

/**
 * **Take one stopped role of a launch up again** — its empty seats start taking tasks waiting for it
 * (`amenbo_core::ops::automation_stop::release_launch_role`). Refused as `holdLaunchRole` is.
 */
export async function releaseLaunchRole(launch: number, role: number): Promise<void> {
  if (!inTauri()) return;
  return invokeAck("automation_launch_role_release", { launchId: launch, roleId: role });
}
