import { useEffect } from "react";
import { daysBetween, timelineModel, todayStr } from "../core/calendar";
import { useHeldTaskDueSpan, useHeldTaskPage } from "../core/reads";
import { t, tf } from "../core/i18n";
import { BlockedChips, PriorityDot } from "../components/atoms";
import { isClosed } from "../core/status";
import { Icon } from "../components/Icon";
import { Pager, usePageOffset, usePageWindow } from "../components/Pager";

// How many undated tasks the no-due bucket reads and lays out; the rest are only counted (kept in step with the
// calendar).
const NODUE_CAP = 24;

/**
 * Timeline (Gantt) view: the tasks that carry a `due` are laid out on one shared time axis. A bar
 * spans the interval between today and the due date — a future due extends right from the today
 * line (time left), a past due extends left from the due date back to it (overdue, red) — and a
 * done task gets the completed colour, so which deadlines are near or blown, and how far the work
 * has come, read at a glance. Tasks with no due cannot sit on the axis and go to the bucket below.
 * The layout arithmetic lives in core/calendar's timelineModel (a pure function).
 *
 * It reads for itself, and only what it draws: one page of the dated tasks, soonest due first, the first and the
 * last due day over all of them — the axis is the same on every page — and the head of the undated ones with
 * their total. All three go to core with the caller's narrowing — the filter chips as `filter`, the words
 * searched for as `text` and the task pinned by its number. A read that failed is told to `onReadError`, and
 * `undefined` once none is.
 */
export function TimelineView({ projectId, filter, text, pin, selectedTaskId, onSelectTask, onReadError }: {
  projectId: number;
  filter: string;
  text: string;
  pin: number | null;
  selectedTaskId: number | null;
  onSelectTask: (id: number) => void;
  onReadError: (error: unknown) => void;
}) {
  const today = todayStr();
  const dated = { projectId, filter: `due:any ${filter}`.trim(), text, pin };
  const at = usePageOffset(`${projectId}|${filter}|${text}`);
  // On the axis the pinned task stands at its own due date, like any other row.
  const page = useHeldTaskPage({ ...dated, pinInOrder: true, sort: "due", limit: at.pageSize, offset: at.offset });
  const pager = usePageWindow(at, page.totalMatched);
  const { span, error: spanError } = useHeldTaskDueSpan(dated);
  const noDue = useHeldTaskPage({
    projectId, filter: `due:none ${filter}`.trim(), sort: "order", limit: NODUE_CAP, text, pin,
  });
  const error = page.error ?? spanError ?? noDue.error;
  useEffect(() => {
    onReadError(error);
    return () => onReadError(undefined);
  }, [error, onReadError]);
  // No row is drawn before the span is known: an axis cut to one page would jump once it arrives.
  const m = timelineModel(span === undefined ? [] : page.tasks, span ?? null, today);

  if (page.totalMatched === 0 && noDue.totalMatched === 0) {
    // A search that could not run found nothing out, so it is not said to have found nothing.
    if (error !== undefined && text !== "") return null;
    return (
      <div className="placeholder">
        <Icon name="calendar" size="lg" />
        <div>{t("cal.empty")}</div>
      </div>
    );
  }

  const relLabel = (due: string): string => {
    const d = daysBetween(today, due);
    if (d === 0) return t("cal.today");
    return d < 0 ? tf("cal.overdueDays", { n: -d }) : tf("cal.inDays", { n: d });
  };

  return (
    <div className="tl">
      {m.rows.length > 0 && (
        <>
          <div className="tl__axis">
            <span className="tl__axispad" />
            <span
              className="tl__ruler"
              style={{ gridTemplateColumns: `minmax(0, ${m.todayPct}fr) auto minmax(0, ${100 - m.todayPct}fr)` }}
            >
              <span className="tl__ruler-date">{m.axisStart}</span>
              <span className="tl__ruler-today">{t("cal.today")}</span>
              <span className="tl__ruler-date tl__ruler-date--end">{m.axisEnd}</span>
            </span>
            <span className="tl__axispad" />
          </div>

          <div className="tl__rows">
            {m.rows.map((r) => (
              <button
                key={r.task.id}
                className={`tl__row ${r.task.id === selectedTaskId ? "tl__row--selected" : ""}`.trim()}
                onClick={() => onSelectTask(r.task.id)}
                title={r.task.title}
                data-pane-select
              >
                <span className="tl__label">
                  <PriorityDot priority={r.task.priority} />
                  <BlockedChips task={r.task} compact />
                  <span className="tl__title">{r.task.title}</span>
                </span>
                <span className="tl__track">
                  <span className="tl__todayline" style={{ left: `${m.todayPct}%` }} />
                  <span
                    className={[
                      "tl__bar",
                      `tl__bar--${r.kind}`,
                      isClosed(r.task.status) ? "tl__bar--closed" : "",
                    ].join(" ").trim()}
                    style={{ left: `${r.leftPct}%`, width: `${r.widthPct}%` }}
                  />
                </span>
                <span className="tl__rel">{relLabel(r.due)}</span>
              </button>
            ))}
          </div>
          <Pager {...pager} />
        </>
      )}

      {noDue.totalMatched > 0 && (
        <div className="cal__nodue">
          <span className="cal__nodue-label">{tf("cal.noDue", { n: noDue.totalMatched })}</span>
          {noDue.tasks.map((tk) => (
            <button
              key={tk.id}
              className={`cal__chip ${tk.id === selectedTaskId ? "cal__chip--selected" : ""}`.trim()}
              title={tk.title}
              onClick={() => onSelectTask(tk.id)}
            >
              <BlockedChips task={tk} compact />
              {tk.title}
            </button>
          ))}
          {noDue.totalMatched > NODUE_CAP && (
            <span className="cal__more">{tf("cal.more", { n: noDue.totalMatched - NODUE_CAP })}</span>
          )}
        </div>
      )}
    </div>
  );
}
