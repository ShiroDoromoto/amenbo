// The "triggers" tab — every trigger of every project, or of the one picked, in one table
// (`AMB-D-1275`): what starts by itself, when, and what holds it back. A trigger starts a run out of
// sight — no pane is open when it does — so this is the one place that says what will.
//
// **It reads core's list, the one the CLI reads** (`amenbo_core::ops::automation_run::trigger_list`),
// so the tab and the terminal cannot disagree on what starts next or why one does not.
//
// **A row is one trigger, under its project's heading.** The columns go from what it is to whether it
// is on: its name, its automation and the role it is aimed at, its condition, when it next starts, what
// holds it back, and the switch. Switched-off ones stay in the table, as off.
//
// **When it next starts is told only for a trigger that starts on time** (`AMB-D-1276`): an `every`
// with no script starts at its time, so the time is drawn, and how long until it. Any other is only
// asked at its time whether to start — by its script or its condition — so the time is when it is
// checked, and the line under it says who decides.
//
// **The line over the table counts them**: how many are on, how many of those are paused, when the
// next one starts and how many starts are waiting — and while the triggers are held, until when, and
// how many start as soon as they are resumed. "Hold all" beside it holds every project's
// (`../components/TriggerHold`).
//
// **A row opens its automation's build screen with the trigger's card open**; the switch beside it
// does not.
import { useEffect, useState, type KeyboardEvent, type ReactNode } from "react";
import { setAutomationTriggerEnabled } from "../core/automations";
import { errText, formatDayTime, t, tf } from "../core/i18n";
import { formatTimeOfDay } from "../core/i18n/format";
import { ErrorNote } from "../components/ErrorNote";
import { OutputTail } from "../components/OutputTail";
import { TriggerHold } from "../components/TriggerHold";
import { countedWords, everyLine } from "./AutomationTrigger";
import type {
  AutomationTriggerHoldDto,
  AutomationTriggerListDto,
  AutomationTriggerRowDto,
} from "../bindings/bindings";

/** How often the times drawn are read against the clock: "in 1 min" goes stale on the minute. */
const TICK_MS = 30_000;

/** An instant as the table draws it: the time of day where it is today, the day as well otherwise. */
export function atLabel(at: string, now: Date): string {
  const when = new Date(at);
  const today =
    when.getFullYear() === now.getFullYear() && when.getMonth() === now.getMonth() && when.getDate() === now.getDate();
  return today ? formatTimeOfDay(when) : formatDayTime(when);
}

/** How long until `at`, in the largest unit that says it. */
export function untilLabel(at: string, now: Date): string {
  const minutes = Math.ceil((new Date(at).getTime() - now.getTime()) / 60_000);
  if (minutes <= 0) return t("auto.trig.soon");
  if (minutes < 60) return tf("auto.trig.inMinutes", { n: minutes });
  if (minutes < 1440) return tf("auto.trig.inHours", { n: Math.floor(minutes / 60) });
  return tf("auto.trig.inDays", { n: Math.floor(minutes / 1440) });
}

/** Until when a hold holds, as words: a time, or until somebody resumes the triggers. */
function untilWords(hold: { until?: string | null }, now: Date): string {
  return hold.until == null ? t("auto.trig.untilResumed") : tf("auto.trig.until", { at: atLabel(hold.until, now) });
}

/**
 * **What a trigger waits for, as its condition column says it** — how often, or "when idle", or on its
 * condition alone, with how few tasks its condition waits for and whether a script decides.
 */
export function conditionLine(row: AutomationTriggerRowDto): string {
  const { trigger } = row;
  const parts: string[] = [];
  if (trigger.when.kind === "every") parts.push(everyLine(trigger.when.minutes));
  if (trigger.when.kind === "idle") parts.push(t("auto.trigger.whenIdle"));
  if (trigger.when.kind === "script") parts.push(t("auto.trigger.whenScript"));
  if (trigger.condition !== undefined) {
    const roles =
      trigger.condition.roleId === undefined || row.conditionRoleName === undefined
        ? []
        : [{ id: trigger.condition.roleId, name: row.conditionRoleName }];
    const what = countedWords(trigger.condition, roles);
    parts.push(
      what === ""
        ? tf("auto.trig.below", { below: trigger.condition.below })
        : tf("auto.trig.belowOf", { what, below: trigger.condition.below }),
    );
  }
  if (trigger.script !== undefined && trigger.when.kind !== "script") parts.push(t("auto.trig.script"));
  return parts.join(t("auto.trig.sep"));
}

/**
 * A cell's two lines — what it says, and the quieter line under it — in the tone it is read in, and
 * under them the end of what a script printed, where a start failed on one.
 */
type Said = { main: ReactNode; sub?: string; tail?: string; tone?: "accent" | "heed" | "stop" | "muted" };

/** **When it next starts** — a time and how long until it, a time it is checked at, or a dash. */
function nextSaid(row: AutomationTriggerRowDto, now: Date): Said {
  const free = row.held === undefined || row.held.kind === "not_yet";
  if (row.startsOnTime && row.trigger.enabled && free) {
    return { main: <b>{atLabel(row.trigger.nextAt, now)}</b>, sub: untilLabel(row.trigger.nextAt, now), tone: "accent" };
  }
  if (!row.startsOnTime && row.held?.kind === "not_yet") {
    return {
      main: tf("auto.trig.checkAt", { at: atLabel(row.trigger.nextAt, now) }),
      sub: row.trigger.script !== undefined || row.trigger.when.kind === "script"
        ? t("auto.trig.byScript")
        : t("auto.trig.byCondition"),
    };
  }
  return { main: "—", tone: "muted" };
}

/**
 * **What holds it back**, the first that does: starts waiting to be taken, a start it could not make,
 * then what core says holds it (`AutomationTriggerHeldDto`). One met while the triggers were held
 * says it starts as soon as they are resumed.
 */
function stateSaid(row: AutomationTriggerRowDto, now: Date): Said {
  const said = heldSaid(row, now);
  if (!row.metWhileHeld) return said;
  const met = t("auto.trig.metWhileHeld");
  return { ...said, sub: said.sub === undefined ? met : `${said.sub}${t("auto.trig.sep")}${met}` };
}

function heldSaid(row: AutomationTriggerRowDto, now: Date): Said {
  if (row.pending > 0) {
    return {
      main: tf("auto.trig.pending", { n: row.pending }),
      sub: row.atRunLimit && row.runLimit !== undefined ? tf("auto.trig.atLimit", { n: row.runLimit }) : undefined,
      tone: "heed",
    };
  }
  const refused = row.trigger.lastRefused;
  if (refused !== undefined) {
    return {
      main: t("auto.trig.refused"),
      sub: `${atLabel(refused.at, now)} ${errText(refused)}`,
      tail: refused.fields.output_tail,
      tone: "stop",
    };
  }
  const held = row.held;
  if (held === undefined) return { main: t("auto.trig.due") };
  switch (held.kind) {
    case "not_yet":
      return { main: t("auto.trig.waitTime") };
    case "paused":
      return { main: t("auto.trig.paused"), sub: t("auto.trig.pausedWhy"), tone: "muted" };
    case "disabled":
      return { main: t("auto.trig.disabled"), tone: "muted" };
    case "not_startable":
      return { main: t("auto.trig.notStartable"), sub: t("auto.trig.notStartableWhy"), tone: "muted" };
    case "never_saved":
      return { main: t("auto.trig.neverSaved"), sub: t("auto.trig.neverSavedWhy"), tone: "muted" };
    case "triggers_held":
      return {
        main: t("auto.trig.held"),
        sub: `${held.allProjects ? t("auto.pick.every") : t("auto.trig.heldThis")}${t("auto.trig.sep")}${untilWords(held, now)}`,
        tone: "muted",
      };
    case "role_held":
      return { main: t("auto.trig.roleHeld"), tone: "muted" };
    case "pending_left":
      return { main: t("auto.trig.pendingLeft"), tone: "muted" };
    case "condition":
      return { main: t("auto.trig.condition"), tone: "muted" };
    case "no_room":
      return {
        main: t("auto.trig.noRoom"),
        sub: tf("auto.trig.noRoomWhy", { n: held.underWay, max: held.max }),
        tone: "muted",
      };
  }
}

/** One cell's two lines, and the output under them. */
function Cell({ said }: { said: Said }) {
  return (
    <td className={said.tone === undefined ? undefined : `trigtab__${said.tone}`}>
      {said.main}
      {said.sub !== undefined && (
        <>
          <br />
          <span className="trigtab__sub">{said.sub}</span>
        </>
      )}
      <OutputTail text={said.tail} />
    </td>
  );
}

/**
 * **The line over the table**: how many are on — and of those, paused — when the next one starts, how
 * many starts wait, and while the triggers are held, until when and how many start once resumed.
 */
export function summaryLine(list: AutomationTriggerListDto, hold: AutomationTriggerHoldDto | undefined, now: Date): string {
  const { tally } = list;
  const parts: string[] = [];
  parts.push(
    tf("auto.trig.sumOn", { n: tally.on }) + (tally.paused > 0 ? tf("auto.trig.sumPaused", { n: tally.paused }) : ""),
  );
  if (tally.nextStartAt !== undefined) parts.push(tf("auto.trig.sumNext", { at: atLabel(tally.nextStartAt, now) }));
  if (tally.pending > 0) parts.push(tf("auto.trig.pending", { n: tally.pending }));
  if (hold !== undefined) parts.push(tf("auto.trig.sumHeld", { until: untilWords(hold, now) }));
  if (tally.metWhileHeld > 0) parts.push(tf("auto.trig.sumMet", { n: tally.metWhileHeld }));
  return parts.join(t("auto.trig.sep"));
}

export function TriggersTab({
  projectId,
  list,
  onOpen,
}: {
  /** The project picked, or `null` for every project. */
  projectId: number | null;
  /** The triggers listed, or `null` before the first answer lands. */
  list: AutomationTriggerListDto | null;
  /** Open a row's automation on its build screen, with the trigger's card open. */
  onOpen: (row: AutomationTriggerRowDto) => void;
}) {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    const tick = window.setInterval(() => setNow(new Date()), TICK_MS);
    return () => window.clearInterval(tick);
  }, []);
  const [error, setError] = useState<string | null>(null);
  const [switching, setSwitching] = useState<number | null>(null);

  if (list === null) return null;

  // Every project's hold is what "hold all" makes and resumes; with one project picked, its own hold
  // is said on the line as well.
  const picked = projectId === null ? undefined : list.projects.find((one) => one.projectId === projectId);
  const hold = list.allProjectsHold ?? picked?.hold;

  const toggle = async (row: AutomationTriggerRowDto, enabled: boolean) => {
    setError(null);
    setSwitching(row.trigger.id);
    try {
      await setAutomationTriggerEnabled(row.trigger.id, enabled);
    } catch (err) {
      setError(errText(err));
    } finally {
      setSwitching(null);
    }
  };

  const onKey = (row: AutomationTriggerRowDto) => (e: KeyboardEvent<HTMLTableRowElement>) => {
    if (e.target !== e.currentTarget) return;
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      onOpen(row);
    }
  };

  // The rows, a heading over each project's.
  const body: ReactNode[] = [];
  let last: number | null = null;
  for (const row of list.rows) {
    if (row.projectId !== last) {
      last = row.projectId;
      const project = list.projects.find((one) => one.projectId === row.projectId);
      body.push(
        <tr key={`project-${row.projectId}`} className="trigtab__project">
          <td colSpan={6}>
            {row.projectName}
            {project?.hold !== undefined && (
              <span className="trigtab__sub">{tf("auto.trig.sumHeld", { until: untilWords(project.hold, now) })}</span>
            )}
          </td>
        </tr>,
      );
    }
    const name = row.trigger.name.trim();
    body.push(
      <tr key={row.trigger.id} className="trigtab__row" tabIndex={0} onClick={() => onOpen(row)} onKeyDown={onKey(row)}>
        <td>
          <b>{name === "" ? conditionLine(row) : name}</b>
        </td>
        <td>
          {row.automationName}
          {row.roleName !== undefined && (
            <>
              <br />
              <span className="trigtab__sub">{tf("auto.trig.toRole", { role: row.roleName })}</span>
            </>
          )}
        </td>
        <td>{conditionLine(row)}</td>
        <Cell said={nextSaid(row, now)} />
        <Cell said={stateSaid(row, now)} />
        <td className="trigtab__switch">
          {/* The switch is not the row's press: it switches the trigger, and opens nothing. */}
          <label onClick={(e) => e.stopPropagation()} onKeyDown={(e) => e.stopPropagation()}>
            <input
              type="checkbox"
              checked={row.trigger.enabled}
              disabled={switching === row.trigger.id}
              onChange={(e) => void toggle(row, e.target.checked)}
            />{" "}
            {row.trigger.enabled ? t("auto.trig.on") : t("auto.trig.off")}
          </label>
        </td>
      </tr>,
    );
  }

  return (
    <>
      <div className="trigtab__head">
        <span className="trigtab__sum">{summaryLine(list, hold, now)}</span>
        <TriggerHold
          projectId={null}
          hold={list.allProjectsHold}
          label={t("auto.trig.holdAll")}
          onRefused={setError}
        />
      </div>
      {error !== null && <ErrorNote tone="quiet">{error}</ErrorNote>}
      {list.rows.length === 0 ? (
        <p className="auto__empty">{t("auto.trig.empty")}</p>
      ) : (
        <>
          <div className="trigtab">
            <table>
              <thead>
                <tr>
                  <th>{t("auto.trig.colTrigger")}</th>
                  <th>{t("auto.trig.colAutomation")}</th>
                  <th>{t("auto.trig.colCondition")}</th>
                  <th>{t("auto.trig.colNext")}</th>
                  <th>{t("auto.trig.colState")}</th>
                  <th className="trigtab__switch">{t("auto.trig.colOnOff")}</th>
                </tr>
              </thead>
              <tbody>{body}</tbody>
            </table>
          </div>
          <p className="trigtab__foot">{t("auto.trig.foot")}</p>
        </>
      )}
    </>
  );
}
