// **What starts on its own, in the project's sidebar** (`AMB-D-1275`) — the triggers of the project
// the workspace is on, under its name: a trigger starts a run with no pane open, so a pane that comes
// up by itself was set going here, and this is where a person sees that it will.
//
// **It reads core's list, the one the CLI and the "triggers" tab read**
// (`amenbo_core::ops::automation_run::trigger_list`), narrowed to this project, so the three cannot
// disagree on what starts next or why one does not.
//
// **A row is one trigger switched on**: its name, its automation and when it files a task, and one
// line on what comes next. Starts waiting to be taken come first, then what holds it back; failing
// both, a trigger that starts on time says when, and one that starts on a condition says when the
// condition is next checked (`AMB-D-1276`: its `nextAt` is no start time). One whose condition was
// checked and did not hold says so, as the tab does, not the time it was checked at. The triggers
// switched off are counted on the last line rather than listed, beside the way to the tab that
// lists them all.
//
// **"Hold this project" holds this project's triggers** for an hour, the rest of today or until
// resumed — the store's hold, the CLI's `trigger-pause` (`../components/TriggerHold`). While it
// holds, the same place says "resume", and the line under the heading says until when.
//
// A project with no trigger at all draws nothing, unless its triggers are held: then the section
// stays, as the one way back.
import { useEffect, useState } from "react";
import { useTriggerList } from "../core/automations";
import { formatDayTime, t, tf } from "../core/i18n";
import { formatTimeOfDay } from "../core/i18n/format";
import { useRefNav } from "../core/refNav";
import { TriggerHold } from "../components/TriggerHold";
import { whenLine } from "../screens/AutomationTrigger";
import type { AutomationTriggerListDto, AutomationTriggerRowDto } from "../bindings/bindings";

/** How often the times drawn are read against the clock: "in 1 min" goes stale on the minute. */
const TICK_MS = 30_000;

/** The sidebar's section for `projectId`, read from the store. Nothing until the first answer lands. */
export function RailTriggers({ projectId }: { projectId: number }) {
  const list = useTriggerList(projectId);
  if (list === null) return null;
  return <RailTriggersOf projectId={projectId} list={list} />;
}

/** An instant as the row says it: the time of day where it is today, the day as well otherwise. */
function atLabel(at: string, now: Date): string {
  const when = new Date(at);
  const today =
    when.getFullYear() === now.getFullYear() && when.getMonth() === now.getMonth() && when.getDate() === now.getDate();
  return today ? formatTimeOfDay(when) : formatDayTime(when);
}

/** How long until `at`, in the largest unit that says it. */
function untilLabel(at: string, now: Date): string {
  const minutes = Math.ceil((new Date(at).getTime() - now.getTime()) / 60_000);
  if (minutes <= 0) return t("auto.trig.soon");
  if (minutes < 60) return tf("auto.trig.inMinutes", { n: minutes });
  if (minutes < 1440) return tf("auto.trig.inHours", { n: Math.floor(minutes / 60) });
  return tf("auto.trig.inDays", { n: Math.floor(minutes / 1440) });
}

/** Until when a hold holds, as words: a time, or until somebody resumes the triggers. */
function untilWords(until: string | null | undefined, now: Date): string {
  return until == null ? t("auto.trig.untilResumed") : tf("auto.trig.until", { at: atLabel(until, now) });
}

/** When the trigger files a task, with its condition's role named as the list carries it. */
function whenOf(row: AutomationTriggerRowDto): string {
  const { condition } = row.trigger;
  const roles =
    condition?.roleId === undefined || row.conditionRoleName === undefined
      ? []
      : [{ id: condition.roleId, name: row.conditionRoleName }];
  return whenLine(row.trigger, roles);
}

/** The first line: the trigger's name, or when it files a task where it has none. */
export function nameLine(row: AutomationTriggerRowDto): string {
  const name = row.trigger.name.trim();
  return name === "" ? whenOf(row) : name;
}

/** The second line: the automation, and when the trigger files a task. */
export function whereLine(row: AutomationTriggerRowDto): string {
  return `${row.automationName}${t("auto.trig.sep")}${whenOf(row)}`;
}

/** The third line and the tone it is read in. */
type Next = { says: string; tone: "accent" | "heed" | "muted" };

/**
 * **What comes next for a trigger**, the first that applies: starts waiting to be taken, then what
 * holds it back, then its next start where it starts on time, or when its condition is next checked.
 */
export function nextLine(row: AutomationTriggerRowDto, now: Date): Next {
  if (row.pending > 0) {
    const waiting = tf("auto.trig.pending", { n: row.pending });
    return { says: row.atRunLimit ? `${waiting}${t("face.trig.atLimit")}` : waiting, tone: "heed" };
  }
  const held = row.held;
  if (held !== undefined) {
    switch (held.kind) {
      case "triggers_held":
        return { says: tf("face.trig.held", { until: untilWords(held.until, now) }), tone: "muted" };
      case "paused":
        return { says: t("auto.trig.paused"), tone: "muted" };
      case "role_held":
        return { says: t("auto.trig.roleHeld"), tone: "muted" };
      case "not_startable":
        return { says: t("auto.trig.notStartable"), tone: "muted" };
      case "never_saved":
        return { says: t("auto.trig.neverSaved"), tone: "muted" };
      case "pending_left":
        return { says: t("auto.trig.pendingLeft"), tone: "muted" };
      case "no_room":
        return { says: t("auto.trig.noRoom"), tone: "muted" };
      case "disabled":
        return { says: t("auto.trig.disabled"), tone: "muted" };
      case "condition":
        return { says: t("auto.trig.condition"), tone: "muted" };
      case "not_yet":
        break;
    }
  }
  const at = atLabel(row.trigger.nextAt, now);
  if (row.startsOnTime) {
    return { says: tf("face.trig.next", { at, left: untilLabel(row.trigger.nextAt, now) }), tone: "accent" };
  }
  return { says: tf("face.trig.check", { at }), tone: "muted" };
}

/** The section drawn from a list already read — the part the tests hand a list to. */
export function RailTriggersOf({ projectId, list, now: fixed }: {
  projectId: number;
  list: AutomationTriggerListDto;
  /** The clock, where a test holds it still. Read and ticked otherwise. */
  now?: Date;
}) {
  const { openTriggers } = useRefNav();
  const [ticked, setTicked] = useState(() => new Date());
  const [refused, setRefused] = useState<string | null>(null);
  useEffect(() => {
    if (fixed !== undefined) return;
    const id = window.setInterval(() => setTicked(new Date()), TICK_MS);
    return () => window.clearInterval(id);
  }, [fixed]);
  const now = fixed ?? ticked;

  const project = list.projects.find((one) => one.projectId === projectId);
  const hold = project?.hold;
  const mine = list.rows.filter((one) => one.projectId === projectId);
  if (mine.length === 0 && hold === undefined) return null;
  const on = mine.filter((one) => one.trigger.enabled);
  const off = mine.length - on.length;

  return (
    <section className="railtrig" aria-label={t("face.trig.title")}>
      <div className="railtrig__head">
        <h3 className="railtrig__title">{t("face.trig.title")}</h3>
        <TriggerHold projectId={projectId} hold={hold} label={t("face.trig.holdThis")} onRefused={setRefused} />
      </div>
      {hold !== undefined && (
        <div className="railtrig__held">{tf("face.trig.held", { until: untilWords(hold.until, now) })}</div>
      )}
      {refused !== null && <div className="railtrig__refused" role="alert">{refused}</div>}
      {on.map((row) => {
        const next = nextLine(row, now);
        return (
          <div className="railtrig__row" key={row.trigger.id}>
            <div className="railtrig__name">{nameLine(row)}</div>
            <div className="railtrig__where">{whereLine(row)}</div>
            <div className={`railtrig__next railtrig__next--${next.tone}`}>{next.says}</div>
          </div>
        );
      })}
      {(off > 0 || openTriggers !== undefined) && (
        <div className="railtrig__foot">
          {off > 0 && tf("face.trig.off", { n: off })}
          {off > 0 && openTriggers !== undefined && t("auto.trig.sep")}
          {openTriggers !== undefined && (
            <button type="button" className="railtrig__all" onClick={() => openTriggers(projectId)}>
              {t("face.trig.seeAll")}
            </button>
          )}
        </div>
      )}
    </section>
  );
}
