// How the workspace's trigger controls say when a hold ends — the sidebar's section
// (`./RailTriggers`), the bar's chip (`./TriggerChip`) and the banner under the bar
// (`./TriggerHoldBanner`) — so the three say the same instant the same way.
import { formatDayTime, t, tf } from "../core/i18n";
import { formatTimeOfDay } from "../core/i18n/format";

/** An instant as the workspace says it: the time of day where it is today, the day as well otherwise. */
export function atLabel(at: string, now: Date): string {
  const when = new Date(at);
  const today =
    when.getFullYear() === now.getFullYear() && when.getMonth() === now.getMonth() && when.getDate() === now.getDate();
  return today ? formatTimeOfDay(when) : formatDayTime(when);
}

/** Until when a hold holds, as words: a time, or until somebody resumes the triggers. */
export function untilWords(until: string | null | undefined, now: Date): string {
  return until == null ? t("auto.trig.untilResumed") : tf("auto.trig.until", { at: atLabel(until, now) });
}
