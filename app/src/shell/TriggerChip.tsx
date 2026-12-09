// **What starts on its own, on the workspace's bar** (`AMB-D-1275`) — how many triggers of every
// project are switched on and when the next of them starts, with the one press that holds them all for
// a while: an hour, the rest of today, or until the reader resumes them.
//
// It is every project's and not the open one's, because a run started from a project nobody has open
// is the one that comes as a surprise. The count is core's (`tally.on`, the sum of the project tabs'
// counts) and so is the next start (`tally.nextStartAt`, `AMB-D-1276`): nothing here counts them again.
//
// **The hold is the store's** (`automation trigger-pause --all-projects` writes the same one), so a hold
// made at the terminal is the one this reads back. While one holds, the chip says so in the heed colour,
// with until when; it is not pressed. The press that resumes is the banner's under the bar
// (`./TriggerHoldBanner`), which says what resuming does before it is pressed.
import { useEffect, useRef, useState } from "react";
import { holdTriggers, useTriggerTurn } from "../core/automations";
import { errText, t, tf } from "../core/i18n";
import { formatTimeOfDay, nextAtShort } from "../core/i18n/format";
import { useRefNav } from "../core/refNav";
import { untilWords } from "./triggerWords";
import type { AutomationTriggerHoldForDto, AutomationTriggerListDto } from "../bindings/bindings";

/** An hour, which is what core holds "hour" for from the press on. */
const HOUR_MS = 3_600_000;

export function TriggerChip({ list }: { list: AutomationTriggerListDto | null }) {
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [refused, setRefused] = useState<string | null>(null);
  const here = useRef<HTMLSpanElement>(null);
  const menu = useRef<HTMLSpanElement>(null);
  const opener = useRef<HTMLButtonElement>(null);
  const { openTriggers } = useRefNav();
  // The next start goes stale when it passes with nothing written; read the list again then.
  useTriggerTurn(list);

  // The menu opens with its first item chosen, and the arrow keys move between the items. Escape, or a
  // press anywhere else, closes it; Escape hands the focus back to the chip.
  useEffect(() => {
    if (!open) return;
    const items = () => [...(menu.current?.querySelectorAll<HTMLButtonElement>("[role=menuitem]") ?? [])];
    items()[0]?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setOpen(false);
        opener.current?.focus();
        return;
      }
      const all = items();
      if (all.length === 0) return;
      const at = all.indexOf(document.activeElement as HTMLButtonElement);
      const moves: Record<string, number> = {
        ArrowDown: (at + 1) % all.length,
        ArrowUp: at <= 0 ? all.length - 1 : at - 1,
        Home: 0,
        End: all.length - 1,
      };
      const to = moves[e.key];
      if (to === undefined) return;
      e.preventDefault();
      all[to].focus();
    };
    const onDown = (e: MouseEvent) => {
      if (here.current !== null && !here.current.contains(e.target as Node)) setOpen(false);
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("mousedown", onDown);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("mousedown", onDown);
    };
  }, [open]);

  if (list === null) return null;
  const hold = list.allProjectsHold;
  // Nothing switched on and nothing held: there is nothing that would start, and nothing to stop.
  if (hold === undefined && list.tally.on === 0) return null;

  const press = async (move: () => Promise<void>) => {
    setOpen(false);
    setRefused(null);
    setBusy(true);
    try {
      await move();
    } catch (err) {
      setRefused(errText(err));
    } finally {
      setBusy(false);
    }
  };

  const said = refused !== null && <span className="trigchip__refused" role="alert">{refused}</span>;

  if (hold !== undefined) {
    return (
      <span className="trigchip trigchip--held">
        <span className="trigchip__pause" aria-hidden="true">❚❚</span>
        {tf("auto.trig.chipHeld", { until: untilWords(hold.until, new Date()) })}
      </span>
    );
  }

  const next = list.tally.nextStartAt;
  const words = next
    ? tf("auto.trig.chipNext", { n: list.tally.on, at: nextAtShort(next) })
    : tf("auto.trig.chip", { n: list.tally.on });
  const spans: readonly { span: AutomationTriggerHoldForDto; label: string }[] = [
    { span: "hour", label: tf("auto.trig.forHourUntil", { at: formatTimeOfDay(new Date(Date.now() + HOUR_MS)) }) },
    { span: "today", label: t("auto.trig.forToday") },
    { span: "untilResumed", label: t("auto.trig.untilIResume") },
  ];

  return (
    <span className="trigchip__at" ref={here}>
      <button
        type="button"
        ref={opener}
        className="workspace__action trigchip"
        aria-haspopup="menu"
        aria-expanded={open}
        disabled={busy}
        onClick={() => setOpen((was) => !was)}
      >
        <span className="trigchip__dot" aria-hidden="true" />
        {words}
      </button>
      {said}
      {open && (
        <span className="trigchip__menu" role="menu" ref={menu} aria-label={t("auto.trig.holdEvery")}>
          <b className="trigchip__head">{t("auto.trig.holdEvery")}</b>
          <span className="trigchip__lead">{t("auto.trig.holdEveryLead")}</span>
          {spans.map((one) => (
            <button
              key={one.span}
              type="button"
              role="menuitem"
              tabIndex={-1}
              className="trigchip__one"
              onClick={() => void press(() => holdTriggers(null, one.span))}
            >
              {one.label}
            </button>
          ))}
          {openTriggers !== undefined && (
            <>
              <span className="trigchip__rule" role="separator" />
              <button
                type="button"
                role="menuitem"
                tabIndex={-1}
                className="trigchip__one trigchip__list"
                onClick={() => {
                  setOpen(false);
                  openTriggers(null);
                }}
              >
                {t("auto.trig.openList")}
              </button>
            </>
          )}
        </span>
      )}
    </span>
  );
}
