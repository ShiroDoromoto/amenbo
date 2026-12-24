import { useCallback, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { Actor, Priority, Schedule, Status, TaskCard } from "../mock/types";
import type { PremiseChangeDto } from "../bindings/bindings";
import { dueKind, scheduleDay, scheduleText, scheduleTime, todayStr } from "../core/calendar";
import {
  dueLabel, exactLabel, formatDayTime, formatNumber, priorityLabel, statusLabel, t, tf, whenLabel,
} from "../core/i18n";
import { asTyped, isEnterSubmit } from "../core/keys";
import { getSnapshot } from "../core/snapshot";
import { pushNotice } from "../core/notice";
import { STATUS_ALL } from "../core/status";
import { taskRef } from "../core/idref";
import { useRefNav } from "../core/refNav";
import { useShrunkImage } from "../core/shrinkImage";
import { Identicon } from "./identicon";
import { Icon } from "./Icon";

/**
 * The chip a task is called by. The id is the conversational number itself, so what we show and what we copy are the
 * same single ref — `AMB-T-<n>` — and clicking it copies that ref. Copying the namespaced form, not the bare
 * number, is the point: what leaves here gets pasted into commits and PRs, where a bare number names nothing.
 */
export function TaskIdChip({ id }: { id: number }) {
  const [copied, setCopied] = useState(false);
  const label = taskRef(id);
  const copy = async (e: React.MouseEvent) => {
    e.stopPropagation();
    try {
      await navigator.clipboard.writeText(label);
      setCopied(true);
      setTimeout(() => setCopied(false), 1200);
    } catch { /* where the clipboard is unavailable, quietly skip */ }
  };
  return (
    <button type="button" className="idchip" onClick={copy} title={t("id.copyTip")}>
      {copied ? t("id.copied") : label}
    </button>
  );
}

const PRIORITY_COLOR: Record<Priority, string> = {
  high: "var(--c-pri-high)",
  medium: "var(--c-pri-med)",
  low: "var(--c-pri-low)",
};

/**
 * The side of a facet's avatar, in CSS pixels — the `.facet__base` the image and the identicon both
 * fill (`./components.css`). The ring is drawn inside it, so the image lands a little smaller than
 * this; what it is written here for is the bake (`../core/shrinkImage`), which a size that errs
 * denser does no harm.
 */
const FACET_PX = 18;

export function facetColor(kind: "human" | "ai") {
  return kind === "ai" ? "var(--c-ai)" : "var(--c-human)";
}

/** A distinct identicon seed per facet. The two facets (human / ai) seed off their kind, so they render as different
 * glyphs — tellable apart with no badge, even with no AI icon set. */
export function identiconSeed(actor: Actor) {
  return actor.kind;
}

/**
 * **A facet as a reader knows it** — the roster's name and face for `human` or `ai`, falling back to
 * the facet's own word before the roster has loaded. For a stamp that says which facet did something
 * and carries nothing more about who (`AMB-D-788`, `AMB-D-989`).
 */
export function facetActor(kind: "human" | "ai"): Actor {
  return getSnapshot().roster.find((a) => a.kind === kind)
    ?? { name: t(kind === "ai" ? "facet.ai" : "facet.human"), kind };
}

// The avatar is the facet's registered image (config human_avatar / ai_avatar) when set,
// otherwise a deterministic identicon seeded per facet so human and AI read as distinct
// without any upload, server, or badge. The facet is conveyed by the ring colour
// (--c-human / --c-ai); the registered AI face or the AI-seeded identicon carries the AI
// identity, so no robot glyph is layered on. Faces come from config and only ride on the
// roster actor (facet_actor keeps assignee/author DTOs face-less to stay light), so
// when the given actor has no avatar of its own we resolve it by kind from the roster.
export function FacetAvatar({ actor, showName }: { actor: Actor; showName?: boolean }) {
  const isAi = actor.kind === "ai";
  const avatar = actor.avatar
    ?? getSnapshot().roster.find((a) => a.kind === actor.kind)?.avatar;
  // A registered avatar is stored at 96px and drawn in an 18px base, so it is baked down to this
  // screen's pixels first (`../core/shrinkImage`) — a fifth of the stored size in one browser step is
  // where the detail breaks up (`AMB-T-5172`).
  const src = useShrunkImage(avatar ?? null, FACET_PX);
  return (
    <span className="facet" title={tf("facet.named", { name: actor.name, facet: t(isAi ? "facet.ai" : "facet.human") })}>
      <span className="facet__base" style={{ borderColor: facetColor(actor.kind) }}>
        {src
          ? <img className="facet__img" src={src} alt="" width={FACET_PX} height={FACET_PX} />
          : <Identicon seed={identiconSeed(actor)} size={FACET_PX} />}
      </span>
      {showName && <span className="facet__name">{actor.name}</span>}
    </span>
  );
}

/**
 * The one control that changes a task's status. Every surface offering the change — board card, list row,
 * inbox row — mounts this, so every value stays reachable everywhere and no surface can express the axis
 * as a two-value toggle (a toggle has to pick a landing status for the user, and picking `todo` silently
 * discards an `in_progress` reservation). It shows the current status by being set to it, so a row carrying
 * this needs no separate StatusBadge — which is also how the two terminals tell themselves apart, both
 * being struck through. It stops propagation itself: it always sits inside a row or card whose own click
 * selects the task, and changing status must not double as selecting.
 *
 * The two terminals do not write on being picked: each asks for its text first ({@link CloseTaskModal}) —
 * `rejected` the reason, `done` the report (`AMB-D-963`) — and hands it on with the status. Cancelling
 * writes nothing, and the control snaps back to the status it is set to.
 *
 * A task still being created is the one case with no control at all: its status cannot move anywhere
 * (`AMB-D-846`), so drawing a pull-down would only be a door that refuses. The status is written out
 * instead, and the ways out of a creation — finishing it, deleting it — are the detail pane's.
 */
export function StatusSelect({ id, status, onStatus, premiseChange, draft, className = "inlineselect" }: {
  id: number;
  status: Status;
  // The text rides along with the status because the two terminals require it: `rejected` its reason
  // (`AMB-D-397`), `done` its report (`AMB-D-963`), refused without it both here and in the write layer.
  // It is absent for every other value.
  onStatus: (id: number, status: Status, text?: string) => void;
  // The holder-side safety net of `AMB-D-366`: the premises pinned on after this task was reserved, if any.
  // Leaving `in_progress` (finishing, blocking) is the moment that must not be missed — so on that
  // transition, with a change present, a firm toast fires before the change is handed on. The transition is
  // never blocked (surface, not veto): the holder may still ship the part that stands on its own.
  premiseChange?: PremiseChangeDto | null;
  // Whether the task is still being created. Every surface that mounts this has the task in hand, so it
  // passes the flag rather than deriving it; the control is the one place that decides what to draw.
  draft?: boolean;
  // The surfaces differ in how the control is dressed — compact among a card's chips, a full button in the
  // detail pane's action row — but it is one control, so the styling is the only thing a caller may vary.
  className?: string;
}) {
  const [closing, setClosing] = useState<ClosingStatus | null>(null);
  const commit = (next: Status, text?: string) => {
    if (status === "in_progress" && next !== "in_progress" && premiseChange) {
      pushNotice(tf("premise.warn", { detail: premiseChangeDetail(premiseChange) }));
    }
    onStatus(id, next, text);
  };
  // Picking a terminal opens the question instead of writing: the toast above fires on the way to the
  // write, so it must not go off for an ending that is still being reconsidered.
  const change = (next: Status) => {
    if (next === "rejected" || next === "done") setClosing(next);
    else commit(next);
  };
  // The status still reads — a row keeps the column it has, and a card the footer it has — but there is
  // nothing to pick. The tooltip is the draft chip's, since that is the whole reason there is no control.
  if (draft) return <span className="meta" title={t("block.draft")}>{statusLabel(status)}</span>;
  return (
    <>
      <select
        className={className}
        value={status}
        title={t("status.changeTip")}
        // The press, not the click: a card is grabbed on `pointerdown` now, and a pull-down that let
        // one through would put the card in hand the moment somebody reached for the status
        // (`../screens/boardDrag`).
        onPointerDown={(e) => e.stopPropagation()}
        onClick={(e) => e.stopPropagation()}
        onChange={(e) => { e.stopPropagation(); change(e.target.value as Status); }}
      >
        {STATUS_ALL.map((s) => (
          <option key={s} value={s}>{statusLabel(s)}</option>
        ))}
      </select>
      {closing && (
        <CloseTaskModal
          id={id}
          status={closing}
          onCancel={() => setClosing(null)}
          onClose={(text) => { setClosing(null); commit(closing, text); }}
        />
      )}
    </>
  );
}

/** The two statuses that end a task, each asked for its text before it is written. */
export type ClosingStatus = "done" | "rejected";

/**
 * What is asked before a task ends: for `rejected`, why it will not be done (`AMB-D-397`); for `done`, what
 * was done (`AMB-D-963`). The text is **required**, and this is the surface that makes it so — the confirm
 * button is dead until something is typed, so there is no path to either terminal that skips it (the CLI's
 * `--reason` and `--report` land the same way, and the commands refuse an empty one whichever door it came
 * through). The status pull-down asks it, and so does the board when a card is let go over the done column.
 *
 * It is a modal and not a native `prompt()`, which the Tauri webview does not implement (see `core/dialog`,
 * where the confirmation dialog had to go native for the same reason — there is no native text prompt to
 * delegate to). Esc and the cancel button both write nothing.
 */
export function CloseTaskModal({ id, status, onCancel, onClose }: {
  id: number;
  status: ClosingStatus;
  onCancel: () => void;
  onClose: (text: string) => void;
}) {
  const [text, setText] = useState("");
  const body = text.trim();
  const submit = () => { if (body) onClose(body); };
  // Spelled out per status rather than assembled, so every key stays a literal the source-key gate reads.
  const words = status === "done"
    ? { title: tf("done.title", { ref: taskRef(id) }), why: t("done.why"), placeholder: t("done.placeholder"), confirm: t("done.confirm"), cancel: t("done.cancel") }
    : { title: tf("reject.title", { ref: taskRef(id) }), why: t("reject.why"), placeholder: t("reject.placeholder"), confirm: t("reject.confirm"), cancel: t("reject.cancel") };
  return createPortal(
    <div
      className="modal__overlay modal__overlay--raised"
      onMouseDown={(e) => e.stopPropagation()}
      onPointerDown={(e) => e.stopPropagation()}
      onClick={(e) => { e.stopPropagation(); if (e.target === e.currentTarget) onCancel(); }}
    >
      <div className="closeask__modal" role="dialog" aria-modal="true" aria-labelledby="closeask-title">
        <div className="closeask__title" id="closeask-title">{words.title}</div>
        <div className="closeask__why">{words.why}</div>
        <textarea
          {...asTyped}
          className="closeask__input"
          autoFocus
          rows={4}
          value={text}
          placeholder={words.placeholder}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            // ⌘/Ctrl+Enter submits, as every other multi-line body in the app does — a bare Enter is a
            // newline, and a reason or a report worth keeping is often more than one line.
            if (isEnterSubmit(e) && (e.metaKey || e.ctrlKey)) { e.preventDefault(); submit(); }
            if (e.key === "Escape") onCancel();
          }}
        />
        <div className="buttonrow">
          <button className="btn btn--primary" disabled={!body} onClick={submit}>
            {words.confirm}
          </button>
          <button className="btn" onClick={onCancel}>{words.cancel}</button>
        </div>
      </div>
    </div>,
    document.body,
  );
}

export function PriorityDot({ priority }: { priority: Priority | null }) {
  if (!priority) return null;
  return (
    <span className="chip" style={{ color: PRIORITY_COLOR[priority] }}>
      <Icon name="dot" /> {priorityLabel(priority)}
    </span>
  );
}

/**
 * The due date, coloured by how it stands against the device's own today (`todayStr()` at render, the same
 * source the calendar and timeline colour by). The label beside it is worded by the backend against the same
 * real day, so colour and wording have to be read off one clock — a colour judged against any other day says
 * "overdue" next to a label that says "tomorrow". A due at an instant carries its time in the label, and turns
 * overdue once that instant has passed.
 */
export function DueChip({ due }: { due: Schedule | null }) {
  if (!due) return null;
  const cls = `due--${dueKind(due, todayStr())}`;
  return <span className={`chip due ${cls}`}><Icon name="calendar" /> {dueLabel(due)}</span>;
}

/**
 * The field that writes a task's start or due. It is the platform's own date input, with the platform's own
 * time input beside it, so the pickers are the ones the reader already knows. What crosses this boundary is
 * `YYYY-MM-DD` for a day, the shape core stores with no time and no zone to lose on the road (`AMB-D-429`),
 * or `YYYY-MM-DD HH:MM` once the time is filled — read on the reader's own clock, the way the CLI's
 * `--due "2026-10-24 9:00"` is, and held as the UTC instant it names (`AMB-D-1082`).
 *
 * The time field is drawn only where `timed` asks for it — the task detail. A task being created takes a
 * day alone, as `task_add` reads it.
 *
 * **The time is optional, and only ever rides on a day.** Emptying it leaves the day alone; taking the day
 * off takes the time with it, since a time on no day names nothing. Changing the day keeps the time on it.
 *
 * **No day is drawn as no day, not as an empty picker.** An empty date input fills itself in with a date
 * of its own as the placeholder, and on the pane that reads as a day somebody set — the one thing this
 * field must never say. So the absence is written out ("none", with the button that begins one), and the
 * pickers appear once there is a day to show or the reader has asked to name one.
 *
 * Taking the day off again has its own button rather than relying on the picker's, which not every
 * platform draws: a date that will not come off is a date the reader cannot take back.
 */
export function DateField({ label, value, onChange, timed = false }: {
  label: string;
  value: Schedule | null;
  onChange: (value: string | null) => void;
  timed?: boolean;
}) {
  // Asked for, but not named yet — the picker is open on a task that has no day. It is local to the
  // field: what the store holds is still nothing, and nothing is written until a day is chosen.
  const [naming, setNaming] = useState(false);

  if (value === null && !naming) {
    return (
      <span>
        <span className="faint">{t("detail.none")}</span>
        <button className="btn" style={{ marginLeft: 6 }} onClick={() => setNaming(true)}>
          {t("detail.add")}
        </button>
      </span>
    );
  }
  const day = value && scheduleDay(value);
  const time = value && scheduleTime(value);
  return (
    <span>
      <input
        type="date"
        className="inlineselect"
        aria-label={label}
        autoFocus={naming}
        value={day ?? ""}
        onChange={(e) => {
          const d = e.target.value;
          onChange(d === "" ? null : time ? `${d} ${time}` : d);
        }}
      />
      {/* No time before there is a day: the time names an hour of that day and nothing else. */}
      {timed && day !== null && (
        <input
          type="time"
          className="inlineselect"
          style={{ marginLeft: 6 }}
          aria-label={tf("date.timeOf", { field: label })}
          value={time ?? ""}
          onChange={(e) => onChange(e.target.value === "" ? day : `${day} ${e.target.value}`)}
        />
      )}
      <button
        className="btn"
        style={{ marginLeft: 6 }}
        onClick={() => {
          setNaming(false);
          // Closing a picker that never got a day is not a write: there is nothing there to clear.
          if (value !== null) onChange(null);
        }}
      >
        {t("date.clear")}
      </button>
    </span>
  );
}

/**
 * The chip that names, in the list itself, the premises blocking a reservation (`ready === false`) before anyone
 * tries to start. A barred circle = an unfinished dependency blocker; a warning triangle = a decision not yet
 * settled as grounds; an hourglass = a declared start day that has not come; a pencil = the creation is not
 * finished (`AMB-D-555`: a task still being written is on the board like any other, and what keeps it from
 * being picked up is the premise, not being hidden); a tag = a value ordered before the task's own that nobody
 * has closed yet, on an axis whose tasks wait along its order (`AMB-D-990`). The pencil
 * carries a word rather than a count — there is nothing to count, and "still being created" is the whole fact.
 * Every `ready === false` has at least one of the five, so the chip row is never empty
 * where a reason exists — an unexplained "cannot start" reads as no reason at all. The reason a
 * reservation was refused only ever appears in a toast that vanishes in 4 seconds, so this is the one permanent place
 * it is visible before starting.
 *
 * **The five are not one step.** Three of them nobody can pass without going and doing something else first — an
 * unfinished blocker, a decision nobody has ruled on, a value nobody has closed — and two resolve on their own or where the reader stands: a
 * start day comes, and a creation is ended by whoever reads it. Drawn on one step they read as one refusal, and the
 * reader who can act is told the same thing as the reader who can only wait. It stays clear of the step a person
 * declared (`status = blocked`), which is the heed one: a premise nobody can pass is drawn above it, not in it.
 *
 * `compact` is for the dense surfaces where the chip shares one line with a row
 * label (calendar, timeline): it drops the count and the chip background and leaves just the mark (the tooltip names
 * what is blocking).
 *
 * `nameBlocker` is for the board, whose columns are the statuses. No line ever joins a card to a blocker in another
 * column, so when that is the only blocker the chip says its status and ref in place of the count, wherever that
 * leaves the card its height (`AMB-D-1295`, {@link NamedBlocker}).
 */
export function BlockedChips({ task, compact = false, nameBlocker = false }: {
  task: TaskCard; compact?: boolean; nameBlocker?: boolean;
}) {
  const { openDimension } = useRefNav();
  const deps = task.blockedBy ?? [];
  const decisions = task.blockedByDecisions ?? [];
  const waiting = task.waitingOnValues ?? [];
  if (task.ready) return null;
  const elsewhere = nameBlocker && deps.length === 1 && deps[0].status !== task.status ? deps[0] : null;
  const names = deps.map((b) => `${taskRef(b.id)} ${b.name}`).join(", ");
  const refs = decisions.map((d) => `${d.ref ?? ""} ${d.name}`.trim()).join(", ");
  const values = waiting.map((w) => `${w.value} (${w.axis})`).join(", ");
  const waitProject = taskProjectId(task);
  const shape = compact ? "chip--blockglyph" : "chip chip--block";
  const stop = `${shape} step-stop`;
  const heed = `${shape} step-heed`;
  return (
    <>
      {deps.length > 0 && (
        <span
          className={stop}
          role="img"
          title={tf("block.deps", { names })}
          aria-label={tf("block.deps", { names })}
        >
          <Icon name="blocked" />
          {elsewhere
            ? <NamedBlocker blocker={elsewhere} />
            : compact ? null : ` ${formatNumber(deps.length)}`}
        </span>
      )}
      {decisions.length > 0 && (
        <span
          className={stop}
          role="img"
          title={tf("block.decisions", { refs })}
          aria-label={tf("block.decisions", { refs })}
        >
          <Icon name="warning" />{compact ? null : ` ${formatNumber(decisions.length)}`}
        </span>
      )}
      {/* The fifth premise (`AMB-D-990`): values ordered before the task's own that nobody has closed
          yet. Only a person closing them clears it, so it stops like a blocker rather than waiting — and
          on the full chip it is a way to where that is done: the axis of the first value it waits on.
          The dense surfaces keep the glyph alone; their rows are presses of their own. */}
      {waiting.length > 0 && (compact || !openDimension || waitProject === null ? (
        <span
          className={stop}
          role="img"
          title={tf("block.waitingOnValues", { values })}
          aria-label={tf("block.waitingOnValues", { values })}
        >
          <Icon name="tag" />{compact ? null : ` ${formatNumber(waiting.length)}`}
        </span>
      ) : (
        <button
          type="button"
          className={`${stop} chip--press`}
          title={tf("block.waitingOnValues", { values })}
          aria-label={tf("block.waitingOnValues", { values })}
          // The card is a press and a drag of its own; this one is neither.
          onPointerDown={(e) => e.stopPropagation()}
          onClick={(e) => { e.stopPropagation(); openDimension(waitProject, waiting[0].dimensionId); }}
        >
          <Icon name="tag" /> {formatNumber(waiting.length)}
        </button>
      ))}
      {task.notStartedUntil && (
        <span
          className={heed}
          role="img"
          title={tf("block.notStarted", { date: scheduleText(task.notStartedUntil) })}
          aria-label={tf("block.notStarted", { date: scheduleText(task.notStartedUntil) })}
        >
          {/* The date, not a count: one start is never plural, and the start itself is the fact. */}
          <Icon name="hourglass" />{compact ? null : ` ${scheduleText(task.notStartedUntil)}`}
        </span>
      )}
      {task.draft && (
        <span
          className={heed}
          role="img"
          title={t("block.draft")}
          aria-label={t("block.draft")}
        >
          <Icon name="pencil" />{compact ? null : ` ${t("chip.draft")}`}
        </span>
      )}
    </>
  );
}

/**
 * The text of the chip for the one blocker in another column: its status and ref, or the count where naming it would
 * make the chip row — and so the card — taller, or run past the card's edge.
 *
 * Whether it fits turns on the other chips of the row, the language and the text size, so it is measured: the row
 * is laid out with each text in turn. Both texts stay in the DOM and only `hidden` moves, which is written here and
 * not through React, so the answer is in place before anything is painted. It depends on nothing the last answer
 * left behind, so it cannot swing between the two.
 */
function NamedBlocker({ blocker }: { blocker: TaskCard["blockedBy"][number] }) {
  const named = useRef<HTMLSpanElement>(null);
  const count = useRef<HTMLSpanElement>(null);
  const fit = useCallback(() => {
    const row = named.current?.parentElement?.parentElement;
    if (!row || !named.current || !count.current) return;
    const show = (name: boolean) => {
      named.current!.hidden = !name;
      count.current!.hidden = name;
    };
    show(false);
    const height = row.offsetHeight;
    show(true);
    // No height is a row that is not laid out, which says nothing about what fits.
    if (height === 0 || row.offsetHeight > height || row.scrollWidth > row.clientWidth) show(false);
  }, []);
  // After every render: any chip of the row may have changed, and they are all drawn by the card.
  useLayoutEffect(() => { fit(); });
  // And when the row's size changes without a render — the text size, or a card scrolled into view, whose
  // layout is skipped until then (`.card`'s `content-visibility`).
  useLayoutEffect(() => {
    const row = named.current?.parentElement?.parentElement;
    if (!row) return;
    const watch = new ResizeObserver(fit);
    watch.observe(row);
    return () => watch.disconnect();
  }, [fit]);
  return (
    <>
      <span ref={named} hidden>
        {tf("block.depNamed", { status: statusLabel(blocker.status), ref: taskRef(blocker.id) })}
      </span>
      <span ref={count}>{formatNumber(1)}</span>
    </>
  );
}

/** The project a task sits in — the placement the Tauri DTO carries, or the mock's bare id. */
export function taskProjectId(task: TaskCard): number | null {
  return task.placement?.project.id ?? task.projectId ?? null;
}

/** How a decision is named where a premise change lists one: the ref plus its title. */
export function premiseDecisionName(d: PremiseChangeDto["addedDecisions"][number]): string {
  return `${d.ref ?? ""} ${d.name ?? t("dec.unknownName")}`.trim();
}

/**
 * What changed under the holder, as one line — the text both premise-change surfaces show (the chip's
 * tooltip, and the firm toast fired on leaving `in_progress`). It lives here, and not inline in each, so the
 * two cannot come to name different subsets of the same change: the reopen axis (`AMB-D-373`) was once in
 * the chip and missing from the toast. The two axes read differently, so the decisions that *stopped being
 * settled* carry a tag — without it they are indistinguishable from the ones newly pinned on.
 */
export function premiseChangeDetail(pc: PremiseChangeDto): string {
  const named = (ds: PremiseChangeDto["addedDecisions"]) => ds.map(premiseDecisionName).join(", ");
  const blockers = pc.addedBlockers.map((b) => `${taskRef(b.id)} ${b.name}`).join(", ");
  const reopened = pc.reopenedDecisions.length > 0
    ? `${t("premise.noLongerSettled")}: ${named(pc.reopenedDecisions)}`
    : "";
  // A value ordered before the task's own, opened again (`AMB-D-990`), written the way the waiting chip
  // writes one — value first, its category beside it.
  const values = pc.reopenedValues.length > 0
    ? `${t("premise.valueReopened")}: ${pc.reopenedValues.map((w) => `${w.value} (${w.axis})`).join(", ")}`
    : "";
  return [blockers, named(pc.addedDecisions), reopened, values].filter(Boolean).join(" / ");
}

/**
 * The holder-side surface of `AMB-D-366` and `AMB-D-373`: a chip on the row of a task whose premises shifted
 * **after it was reserved** — a blocker or an unsettled decision pinned on since it went `in_progress`, or a
 * decision that was already linked and has stopped being settled — each silently withdrawing readiness.
 * A bell = "something changed under your reservation"; the tooltip names what. It sits beside
 * {@link BlockedChips} but reads a different axis — not "why it cannot start" (a live derivation for anyone)
 * but "what changed since *you* took it" (only the holder is at risk) — so it speaks in its own mark. Core
 * only ever fills `premiseChange` for an `in_progress` task that actually acquired one, so the chip draws
 * exactly when it matters and nothing renders otherwise. `compact` drops the count for the dense surfaces,
 * matching `BlockedChips`.
 */
export function PremiseChangedChip({ task, compact = false }: { task: TaskCard; compact?: boolean }) {
  const pc = task.premiseChange;
  if (!pc) return null;
  const detail = premiseChangeDetail(pc);
  const count =
    pc.addedBlockers.length + pc.addedDecisions.length + pc.reopenedDecisions.length + pc.reopenedValues.length;
  const cls = `${compact ? "chip--blockglyph" : "chip chip--premise"} step-heed`;
  return (
    <span className={cls} role="img" title={tf("premise.changed", { detail })} aria-label={tf("premise.changed", { detail })}>
      <Icon name="bell" />{compact ? null : ` ${formatNumber(count)}`}
    </span>
  );
}

/**
 * The same fact as {@link PremiseChangedChip}, spelled out: the detail pane's field naming every premise that
 * moved under the holder, each a chip that navigates to it. It reads a different axis from `blockedBy` (why
 * anyone cannot start it) — here it is what changed since *this* holder took it — so it is its own field,
 * permanent beside the transient toast the safety net fires at status change. The two decision axes are drawn
 * apart: a warning triangle for a premise **pinned on** after the reservation, an open padlock for one
 * already linked whose settlement **came off** (`AMB-D-373`) — one mark for both would leave the reader
 * unable to tell which to go and look at. It lives here rather than in the pane so the axes it draws stay tied to the chip's, and adding one
 * cannot again land in a single surface.
 */
export function PremiseChangedField({ pc, onSelectTask, onSelectDecision }: {
  pc: PremiseChangeDto;
  onSelectTask?: (id: number) => void;
  onSelectDecision?: (id: number) => void;
}) {
  return (
    <div className="detail__field">
      <span className="detail__flabel">{t("detail.premiseChanged")}</span>
      {/* The step is set once, on the field: the bell and every chip under it are the one piece of news, and
          the chips draw in `color: inherit` so they take it (turning accent on hover, being ways in). */}
      <span className="step-heed" title={t("detail.premiseChangedHint")}>
        <Icon name="bell" />{" "}
        {pc.addedBlockers.map((b) => (
          <button
            type="button"
            className="feed__target"
            key={`b${b.id}`}
            style={{ marginRight: 4 }}
            title={t("detail.premiseAdded")}
            onClick={() => onSelectTask?.(b.id)}
          >
            <Icon name="blocked" /> {b.name}
          </button>
        ))}
        {pc.addedDecisions.map((d) => (
          <button
            type="button"
            className="feed__target"
            key={`d${d.id}`}
            style={{ marginRight: 4 }}
            title={t("detail.premiseAdded")}
            onClick={() => onSelectDecision?.(d.id)}
          >
            <Icon name="warning" /> {premiseDecisionName(d)}
          </button>
        ))}
        {pc.reopenedDecisions.map((d) => (
          <button
            type="button"
            className="feed__target"
            key={`r${d.id}`}
            style={{ marginRight: 4 }}
            title={t("detail.premiseReopened")}
            onClick={() => onSelectDecision?.(d.id)}
          >
            <Icon name="unlock" /> {premiseDecisionName(d)}
          </button>
        ))}
        {/* A reopened value is not a record to go to, so it is named rather than pressed — in the tag the
            waiting chip draws a value with. */}
        {pc.reopenedValues.map((w) => (
          <span
            className="feed__target"
            key={`v${w.axis}=${w.value}`}
            style={{ marginRight: 4 }}
            title={t("detail.premiseValueReopened")}
          >
            <Icon name="tag" /> {w.value} ({w.axis})
          </span>
        ))}
      </span>
    </div>
  );
}

/**
 * Inbox only: the chip showing when the activity that put this in the inbox last happened. `at` is RFC3339 UTC; null
 * (time unknown) renders nothing. Formatted as month/day plus time, in the locale dates are written
 * in (`dateLocale`).
 */
export function TriggeredAtChip({ at }: { at?: string | null }) {
  if (!at) return null;
  const label = formatDayTime(new Date(at));
  if (!label) return null;
  return <span className="chip" title={at}><Icon name="clock" /> {label}</span>;
}

/**
 * When a timeline row happened — the meta line under a comment, an activity line and a search hit.
 * Two readings at once: the wording `whenLabel` picks (relative while that still reads as a time, the
 * day once it does not), and the instant to the second on the `title`. Without the second one the GUI
 * is the only face that cannot answer *when exactly*, which the CLI has always printed.
 *
 * `editedAt` draws the "edited, <when>" mark the same way, so the two halves of the line never
 * disagree about how a time is written.
 */
export function When({ at, editedAt }: { at: string; editedAt?: string | null }) {
  return (
    <>
      <span title={exactLabel(at)}>{whenLabel(at)}</span>
      {editedAt && (
        <span className="faint">
          {" · "}{t("comment.edited")}{" "}
          <span title={exactLabel(editedAt)}>{whenLabel(editedAt)}</span>
        </span>
      )}
    </>
  );
}
