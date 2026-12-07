// **What the automation holds across its roles, on the build screen's "Whole" tab**
// (`./AutomationBuildScreen`, `AMB-D-1265`): the most runs that go at once, and who a failed round is
// filed to, each a card down the tab's right beside the table of roles (`./AutomationRoles`). What is
// one role's — how it starts, how many it has, the triggers aimed at it — is on the "Roles" tab
// instead, one role at a time.
//
// **The most runs that go at once across the roles** (`AMB-D-1145`): "No limit" by default, where as
// many go as the headcounts come to. Set, it is stepped from 1 to the cap core sets, and taken back to
// no limit with a press. It is first set at the headcounts added up, the most that go at once without
// one. Like a headcount it is part of the draft (`AMB-D-1005`).
//
// **A number is held before it is written** (`AMB-D-1189`). A headcount or the run limit is stepped
// press after press, and a write and a read again each press made the number slow to move and, pressed
// fast, land on another than the one pressed to. So a number is held (`useHeldNumbers`): the box moves
// on the press, and the number is written once, 0.8 seconds after it was last changed — each change
// counting the 0.8 seconds again. "Save", and leaving the screen, write what is held first; "Discard
// changes" drops it. A number typed out of range is not handed on, and keeps "Save" held back while it
// stands in its box, so what is saved is never other than what is shown. Taking the limit back to no
// limit, or setting one, is a single press and writes at once. The build screen keeps what is held, so
// the headcount on the "Roles" tab and the limit here are held the same way.
//
// **Whether the roles are ranked, and their ranking** (`AMB-D-1267`): a box to tick, and while it is
// ticked the roles in their ranking under it (`./PriorityList`), moved by a drag or by its up and down chevrons. It
// is set whether there is a run limit or not, and acts only where the limit holds the runs back. Like
// the run limit it is part of the draft: each change is written at once, and "Save" saves it.
//
// **Who failures are filed to, and the classification its task is filed with** (`AMB-D-1129`), are
// shown as they stand: who, and a chip for each value chosen, "axis: value". "Change" opens the
// pulldown and the rows of values. A setting kept apart from the saved versions (`AMB-D-1119`), it is
// written at once and neither "Save" nor "Discard changes" keeps or undoes it. A refusal is drawn once,
// at the top of the column, in the words core wrote.
//
// **Who failures are filed to is marked required.** A launch is refused while nobody is chosen
// (`not_ready_automation_no_failures_to`), so a definition with none opens on the pulldown at "Choose
// one", which cannot be picked back once something else is. The roles offered are this automation's
// own, in their order, but for those a trigger starts: they take no task, so core refuses them
// (`AMB-D-1142`).
//
// **The classification is a row per axis** the project classifies tasks on, its values pressed the
// way the built-in that files a task has them pressed (`./AutomationMakeTaskCfg`), one value an axis.
// Amenbo guesses none. A required axis left empty is said once per axis, as core counts it, whether the
// rows are open or not — the save and the launch check refuse it, and the reason the head lists is the
// same one. A closed value cannot be newly chosen; one already chosen stays on its row so it can be
// taken off.
//
// **A trigger aimed at no role** leaves its task to a session, and the "Roles" tab lists none of it.
// So the tab lists those under the table of roles (`AutomationLooseTriggers`), each opening its card.
import { useCallback, useEffect, useRef, useState } from "react";
import {
  editAutomation,
  editAutomationRole,
  setAutomationPrioritized,
  setAutomationPriorityOrder,
  setAutomationRunLimit,
} from "../core/automations";
import { errText, t, tf } from "../core/i18n";
import { ErrorNote } from "../components/ErrorNote";
import { Stepper } from "../components/Stepper";
import { ClassRows, classAxes } from "./automationParts";
import { triggerLabel } from "./AutomationTrigger";
import { PriorityList, rankedRoles } from "./PriorityList";
import type { FromField } from "./AutomationSaved";
import type {
  AutomationDetailDto,
  AutomationFailuresToDto,
  AutomationTriggerDto,
} from "../bindings/bindings";

/** The pulldown's value for who failures are filed to: `""` for nobody yet. */
function failuresValue(to: AutomationFailuresToDto | undefined): string {
  if (to === undefined) return "";
  return to.kind === "human" ? "human" : `role:${to.roleId}`;
}

function failuresOf(value: string): AutomationFailuresToDto | null {
  if (value === "human") return { kind: "human" };
  if (value.startsWith("role:")) return { kind: "role", roleId: Number(value.slice("role:".length)) };
  return null;
}

/** Who failures are filed to, in words: the person, a role, or nobody yet. */
function failuresLine(automation: AutomationDetailDto, value: string): string {
  if (value === "") return t("auto.side.failuresNone");
  if (value === "human") return t("auto.side.failuresHuman");
  const role = automation.roles.find((one) => `role:${one.id}` === value);
  return tf("auto.side.failuresRole", { role: role?.name ?? value.slice("role:".length) });
}

/** The reason core gives for a required axis the failed round's task would be filed with no value on. */
const AXIS_EMPTY = "not_ready_automation_failure_axis_empty";

/**
 * **Who failures are filed to, and what their task is classified under**: as they stand, with
 * "Change" opening the pulldown and a row of values per axis. Each required axis core finds empty is
 * said under it, open or not.
 */
function FailuresCard({ automation, write }: {
  automation: AutomationDetailDto;
  write: (patch: Parameters<typeof editAutomation>[1]) => void;
}) {
  const failures = failuresValue(automation.failuresTo);
  // Nobody chosen yet is a launch refused, so the card opens on the pulldown.
  const [open, setOpen] = useState(failures === "");
  const empty = automation.saveBlocks.filter((block) => block.code === AXIS_EMPTY).map((block) => block.fields.axis ?? "");
  const chosen = classAxes(automation.projectId, automation.failureValues).flatMap((axis) =>
    axis.values
      .filter((value) => automation.failureValues.includes(value.id))
      .map((value) => ({ id: value.id, line: tf("auto.side.failureChip", { axis: axis.name, value: value.name }) })),
  );
  return (
    <div className="autocard autoside__failures">
      <span className="autocard__label">
        {t("auto.side.failuresTo")}
        <span className="autostep__req">{t("auto.side.required")}</span>
      </span>
      {open ? (
        <select
          aria-label={t("auto.side.failuresTo")}
          value={failures}
          onChange={(e) => {
            const to = failuresOf(e.target.value);
            if (to !== null) write({ failuresTo: to });
          }}
        >
          {failures === "" && (
            <option value="" disabled>
              {t("auto.side.failuresNone")}
            </option>
          )}
          {automation.roles
            .filter((role) => role.startsBy === "task" || failures === `role:${role.id}`)
            .map((role) => (
              <option key={role.id} value={`role:${role.id}`}>
                {tf("auto.side.failuresRole", { role: role.name })}
              </option>
            ))}
          <option value="human">{t("auto.side.failuresHuman")}</option>
        </select>
      ) : (
        <span className="autoside__who">{failuresLine(automation, failures)}</span>
      )}
      <div className="autoside__class">
        <span className="autocard__label">{t("auto.side.failureClass")}</span>
        {open ? (
          <ClassRows
            projectId={automation.projectId}
            chosen={automation.failureValues}
            onChange={(failureValues) => write({ failureValues })}
          />
        ) : (
          chosen.map((one) => (
            <span key={one.id} className="autoside__chip">
              {one.line}
            </span>
          ))
        )}
        <button type="button" className="autoside__change" aria-expanded={open} onClick={() => setOpen((now) => !now)}>
          {t(open ? "auto.side.failureDone" : "auto.side.failureChange")}
        </button>
      </div>
      {empty.map((axis) => (
        <div key={axis} className="autoside__why" role="status">
          {tf("auto.side.failureAxisEmpty", { axis })}
        </div>
      ))}
    </div>
  );
}

/** The fewest a role can have. The most is core's (`AutomationDetailDto.maxHeadcount`). */
export const MIN_HEADCOUNT = 1;

/** The fewest runs a limit lets go at once. The most is core's (`AutomationDetailDto.maxRunLimit`). */
const MIN_RUN_LIMIT = 1;

/**
 * **The most runs that go at once across the roles**, as a card: "No limit" with a press to set one,
 * or a stepper with a press to take it back to no limit. A limit is first set at the headcounts added
 * up, the most that go at once without one, within the cap.
 */
function RunLimitCard({ automation, limit, total, write, step, refuse }: {
  automation: AutomationDetailDto;
  /** The limit the box shows: one held, or the one the definition holds. */
  limit: number | undefined;
  total: number;
  /** Set a limit, or take it back to none, at once. */
  write: (limit: number | null) => void;
  /** Step the limit, held to be written once the reader stops. */
  step: (limit: number) => void;
  refuse: (refused: boolean) => void;
}) {
  return (
    <div className="autocard autoside__limit">
      <span className="autocard__label">{t("auto.side.runLimit")}</span>
      {limit === undefined ? (
        <span className="autoside__limitset">
          <span>{t("auto.side.runLimitNone")}</span>
          <button
            type="button"
            className="btn"
            onClick={() => write(Math.min(Math.max(total, MIN_RUN_LIMIT), automation.maxRunLimit))}
          >
            {t("auto.side.runLimitSet")}
          </button>
        </span>
      ) : (
        <span className="autoside__limitset">
          <Stepper
            value={limit}
            min={MIN_RUN_LIMIT}
            max={automation.maxRunLimit}
            label={t("auto.side.runLimit")}
            valueTemplate={t("auto.side.runLimitValue")}
            lessLabel={t("auto.side.headcountLess")}
            moreLabel={t("auto.side.headcountMore")}
            onStep={step}
            onRefused={refuse}
          />
          <button type="button" className="autoside__limitclear" onClick={() => write(null)}>
            {t("auto.side.runLimitClear")}
          </button>
        </span>
      )}
    </div>
  );
}

/**
 * **Whether the roles are ranked, and their ranking**, as a card: the box to tick, and under it while it
 * is ticked the roles in their ranking.
 */
function PriorityCard({ automation, setOn, setOrder }: {
  automation: AutomationDetailDto;
  setOn: (on: boolean) => void;
  setOrder: (roleIds: number[]) => void;
}) {
  return (
    <div className="autocard autoside__priority">
      <label className="autoside__prioritized">
        <input type="checkbox" checked={automation.prioritized} onChange={(e) => setOn(e.target.checked)} />
        <span>{t("auto.side.prioritized")}</span>
      </label>
      {automation.prioritized && <PriorityList roles={rankedRoles(automation.roles)} onOrder={setOrder} />}
    </div>
  );
}

/** How long a number stands unchanged before it is written (`AMB-D-1189`). */
export const HOLD_MS = 800;

/** Sends a write with no field to mark beside. */
const direct: FromField = (write) => write();

/** Which number is held: a role's headcount, or the run limit. */
export type HeldKey = `role:${number}` | "limit";

/** The number the definition holds now for a key; undefined for a role that is gone or no limit. */
function written(automation: AutomationDetailDto, key: HeldKey): number | undefined {
  if (key === "limit") return automation.runLimit;
  const id = Number(key.slice("role:".length));
  return automation.roles.find((role) => role.id === id)?.headcount;
}

/**
 * **The numbers stepped here and not yet written** (`AMB-D-1189`), kept by the build screen so its own
 * "Save" can write them first. A number is held from the press that changes it until the definition
 * holds it, so the box never goes back to the number before while the write is on its way.
 */
export type HeldNumbers = {
  /** The headcount the role's box shows: the one held, or the one the definition holds. */
  headcount: (roleId: number, now: number) => number;
  /** The run limit the box shows. */
  runLimit: (now: number | undefined) => number | undefined;
  /** Hold a number, written 0.8 seconds after the last one held. */
  hold: (key: HeldKey, value: number) => void;
  /** Write every number held now, and stop the wait. Refused with core's reason if a write is. */
  flush: () => Promise<void>;
  /** Forget a number held, or every one, without writing it. */
  drop: (key?: HeldKey) => void;
  /** Whether a number is held that the definition does not hold yet. */
  pending: boolean;
  /** Whether this one is: a role's headcount, counted unsaved for that role, or the run limit, counted
   *  for the whole automation (`./AutomationBuildScreen`). */
  holding: (key: HeldKey) => boolean;
  /** Whether a box holds a number typed out of range. */
  refused: boolean;
  /** Tell whether a box holds a number typed out of range. */
  refuse: (key: HeldKey, refused: boolean) => void;
  /** What core refused the last write held here with, until the next number is held. */
  failed: string | null;
};

export function useHeldNumbers(
  id: number,
  automation: AutomationDetailDto | null,
  /** Notes the field the event is on, so the "Written" mark stands beside it (`./AutomationSaved`). */
  fromHere?: () => FromField,
): HeldNumbers {
  // The numbers held, each with the field it was held from, and the number last sent for each.
  const held = useRef(new Map<HeldKey, { value: number; from: FromField | undefined }>());
  const sent = useRef(new Map<HeldKey, number>());
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [heldNow, setHeldNow] = useState<ReadonlyMap<HeldKey, number>>(new Map());
  const [refusedKeys, setRefusedKeys] = useState<ReadonlySet<HeldKey>>(new Set());
  const [failed, setFailed] = useState<string | null>(null);

  const redraw = useCallback(
    () => setHeldNow(new Map([...held.current].map(([key, one]): [HeldKey, number] => [key, one.value]))),
    [],
  );
  const stopWait = useCallback(() => {
    if (timer.current !== null) clearTimeout(timer.current);
    timer.current = null;
  }, []);

  const flush = useCallback((): Promise<void> => {
    stopWait();
    const writes = [...held.current]
      .filter(([key, one]) => sent.current.get(key) !== one.value)
      .map(([key, { value, from }]) => {
        sent.current.set(key, value);
        const send = () =>
          key === "limit"
            ? setAutomationRunLimit(id, value)
            : editAutomationRole(Number(key.slice("role:".length)), { headcount: value });
        return (from ?? direct)(send).catch((e: unknown) => {
          if (sent.current.get(key) === value) sent.current.delete(key);
          setFailed(errText(e));
          throw e;
        });
      });
    return Promise.all(writes).then(() => undefined);
  }, [id, stopWait]);

  const hold = (key: HeldKey, value: number) => {
    setFailed(null);
    held.current.set(key, { value, from: fromHere?.() });
    redraw();
    stopWait();
    timer.current = setTimeout(() => {
      timer.current = null;
      flush().catch(() => undefined);
    }, HOLD_MS);
  };

  const drop = (key?: HeldKey) => {
    if (key === undefined) {
      held.current.clear();
      sent.current.clear();
    } else {
      held.current.delete(key);
      sent.current.delete(key);
    }
    if (held.current.size === 0) stopWait();
    redraw();
  };

  // A number the definition has come to hold is no longer held: written, or stepped back to it.
  useEffect(() => {
    if (automation === null) return;
    let changed = false;
    for (const [key, one] of held.current) {
      if (written(automation, key) !== one.value) continue;
      held.current.delete(key);
      sent.current.delete(key);
      changed = true;
    }
    if (!changed) return;
    if (held.current.size === 0) stopWait();
    redraw();
  }, [automation, redraw, stopWait]);

  // Leaving the screen, or going to another automation, writes what is held first.
  useEffect(() => {
    const numbers = held.current;
    const last = sent.current;
    return () => {
      flush().catch(() => undefined);
      numbers.clear();
      last.clear();
    };
  }, [flush]);

  const refuse = useCallback((key: HeldKey, refused: boolean) => {
    setRefusedKeys((now) => {
      if (now.has(key) === refused) return now;
      const next = new Set(now);
      if (refused) next.add(key);
      else next.delete(key);
      return next;
    });
  }, []);

  return {
    headcount: (roleId, now) => heldNow.get(`role:${roleId}`) ?? now,
    runLimit: (now) => (now === undefined ? undefined : heldNow.get("limit") ?? now),
    hold,
    flush,
    drop,
    pending: heldNow.size > 0,
    holding: (key) => heldNow.has(key),
    refused: refusedKeys.size > 0,
    refuse,
    failed,
  };
}

/**
 * The cards down the "Whole" tab's right: the run limit, the ranking of the roles, then who failures are
 * filed to.
 */
export function AutomationSettings({
  automation,
  held,
}: {
  automation: AutomationDetailDto;
  /** The numbers stepped and not yet written, kept by the build screen (`useHeldNumbers`). */
  held: HeldNumbers;
}) {
  const [refused, setRefused] = useState<string | null>(null);

  const write = (patch: Parameters<typeof editAutomation>[1]) => {
    setRefused(null);
    editAutomation(automation.id, patch).catch((e: unknown) => setRefused(errText(e)));
  };
  const writeRunLimit = (limit: number | null) => {
    setRefused(null);
    held.drop("limit");
    setAutomationRunLimit(automation.id, limit).catch((e: unknown) => setRefused(errText(e)));
  };
  const writeRanking = (send: () => Promise<void>) => {
    setRefused(null);
    send().catch((e: unknown) => setRefused(errText(e)));
  };
  const headcounts = automation.roles.reduce((sum, role) => sum + held.headcount(role.id, role.headcount), 0);
  const shownRefusal = refused ?? held.failed;

  return (
    <div className="autoside">
      {shownRefusal !== null && <ErrorNote tone="quiet">{shownRefusal}</ErrorNote>}
      <RunLimitCard
        automation={automation}
        limit={held.runLimit(automation.runLimit)}
        total={headcounts}
        write={writeRunLimit}
        step={(next) => {
          setRefused(null);
          held.hold("limit", next);
        }}
        refuse={(no) => held.refuse("limit", no)}
      />
      <PriorityCard
        automation={automation}
        setOn={(on) => writeRanking(() => setAutomationPrioritized(automation.id, on))}
        setOrder={(roleIds) => writeRanking(() => setAutomationPriorityOrder(automation.id, roleIds))}
      />
      <FailuresCard automation={automation} write={write} />
    </div>
  );
}

/**
 * **The triggers aimed at no role**, or at one no longer there, under the table of roles: each in a box
 * that says it as a role's card does (`triggerLabel`), opening its card. Nothing is drawn while there are none.
 */
export function AutomationLooseTriggers({
  automation,
  onOpen,
}: {
  automation: AutomationDetailDto;
  onOpen: (trigger: AutomationTriggerDto) => void;
}) {
  const loose = automation.triggers.filter(
    (one) => one.roleId === undefined || automation.roles.every((role) => role.id !== one.roleId),
  );
  if (loose.length === 0) return null;
  return (
    <div className="autocard autocard--wrap">
      <span className="autocard__label autocard__label--line">{t("auto.build.triggersLoose")}</span>
      {loose.map((trigger) => (
        <button key={trigger.id} type="button" className="autorole__trigger" onClick={() => onOpen(trigger)}>
          {triggerLabel(trigger, automation.roles)}
        </button>
      ))}
    </div>
  );
}
