import { useEffect, useState } from "react";
import { monthMatrix, todayStr, shiftMonth, dueKind, parseYmd } from "../core/calendar";
import { useHeldTaskDueDays, useHeldTaskPage } from "../core/reads";
import { monthLabel, t, tf, weekdayLabels } from "../core/i18n";
import { BlockedChips } from "../components/atoms";
import { isClosed } from "../core/status";
import { Icon } from "../components/Icon";

// How many undated tasks the no-due bucket reads and lays out; the rest are only counted, so a backlog that is
// mostly undated stays cheap.
const NODUE_CAP = 24;

/**
 * The month-grid calendar view. Tasks with a `due` land in that day's cell; the view can page
 * between months, jump to today, and highlights today's cell. Tasks with no due date go to a
 * dedicated bucket under the grid, since the month grid has nowhere to put them.
 *
 * It reads for itself, and only what it draws: the first few tasks due on each day of the grid with the day's
 * total — what a cell does not stack becomes its "N more" line — and the head of the undated ones with theirs.
 * Both go to core with the caller's narrowing — the filter chips as `filter`, the words searched for as `text`
 * and the task pinned by its number. A read that failed is told to `onReadError`, and `undefined` once none is.
 */
export function CalendarView({ projectId, filter, text, pin, selectedTaskId, onSelectTask, onReadError }: {
  projectId: number;
  filter: string;
  text: string;
  pin: number | null;
  selectedTaskId: number | null;
  onSelectTask: (id: number) => void;
  onReadError: (error: unknown) => void;
}) {
  const today = todayStr();
  const [ty, tm] = parseYmd(today); // tm is 1..12
  // The month on screen (month is 0..11), starting on today's.
  const [{ year, month }, setYM] = useState({ year: ty, month: tm - 1 });

  const days = monthMatrix(year, month).flat();
  const dated = useHeldTaskDueDays({ projectId, filter, from: days[0], to: days[days.length - 1], text, pin });
  const noDue = useHeldTaskPage({
    projectId, filter: `due:none ${filter}`.trim(), sort: "order", limit: NODUE_CAP, text, pin,
  });
  const error = dated.error ?? noDue.error;
  useEffect(() => {
    onReadError(error);
    return () => onReadError(undefined);
  }, [error, onReadError]);
  const byDay = new Map(dated.days.map((d) => [d.day, d]));
  const weekdays = weekdayLabels();

  const go = (delta: number) => setYM((s) => shiftMonth(s.year, s.month, delta));
  const goToday = () => setYM({ year: ty, month: tm - 1 });

  return (
    <div className="cal">
      <div className="cal__head">
        <button className="cal__nav" onClick={() => go(-1)} title={t("cal.prevMonth")}><Icon name="chevronLeft" /></button>
        <span className="cal__month">{monthLabel(year, month)}</span>
        <button className="cal__nav" onClick={() => go(1)} title={t("cal.nextMonth")}><Icon name="chevronRight" /></button>
        <button className="cal__todaybtn" onClick={goToday}>{t("cal.today")}</button>
      </div>

      <div className="cal__weekdays">
        {weekdays.map((w) => <div key={w} className="cal__weekday">{w}</div>)}
      </div>

      <div className="cal__grid">
        {days.map((day) => {
          const [, mo, dom] = parseYmd(day);
          const inMonth = mo === month + 1;
          const due = byDay.get(day);
          const shown = due?.first ?? [];
          const extra = (due?.total ?? 0) - shown.length;
          return (
            <div
              key={day}
              className={[
                "cal__cell",
                inMonth ? "" : "cal__cell--out",
                day === today ? "cal__cell--today" : "",
              ].join(" ").trim()}
            >
              <div className="cal__date">{dom}</div>
              {shown.map((tk) => (
                <button
                  key={tk.id}
                  className={[
                    "cal__chip",
                    `cal__chip--${dueKind(tk.due!, today)}`,
                    tk.id === selectedTaskId ? "cal__chip--selected" : "",
                    isClosed(tk.status) ? "cal__chip--closed" : "",
                  ].join(" ").trim()}
                  title={tk.title}
                  onClick={() => onSelectTask(tk.id)}
                  data-pane-select
                >
                  <BlockedChips task={tk} compact />
                  {tk.title}
                </button>
              ))}
              {extra > 0 && <div className="cal__more">{tf("cal.more", { n: extra })}</div>}
            </div>
          );
        })}
      </div>

      {noDue.totalMatched > 0 && (
        <div className="cal__nodue">
          <span className="cal__nodue-label">{tf("cal.noDue", { n: noDue.totalMatched })}</span>
          {noDue.tasks.map((tk) => (
            <button
              key={tk.id}
              className={`cal__chip ${tk.id === selectedTaskId ? "cal__chip--selected" : ""}`.trim()}
              title={tk.title}
              onClick={() => onSelectTask(tk.id)}
              data-pane-select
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
