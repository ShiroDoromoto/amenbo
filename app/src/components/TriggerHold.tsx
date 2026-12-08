// **Hold the triggers, or resume them** (`AMB-D-1275`) — one press that stops every trigger of every
// project, or of one, from starting anything for a while: an hour, the rest of today, or until the
// reader resumes them. While they are held, the same place says "resume" instead.
//
// **The hold is kept in the store, not on this screen**, so a hold written at the terminal
// (`automation trigger-pause`) is the one read back here, and one made here holds for the CLI too.
// Runs already under way go on; only what would start next is held.
//
// It stands over the "triggers" tab's table (`../screens/TriggersTab`) and is written to be stood
// anywhere else the triggers are held from — it takes the project and the hold, and reads nothing.
import { useEffect, useRef, useState } from "react";
import { holdTriggers, resumeTriggers } from "../core/automations";
import { errText, t } from "../core/i18n";
import type { AutomationTriggerHoldDto, AutomationTriggerHoldForDto } from "../bindings/bindings";

/** The three spans a hold is made for, in the order the menu offers them. */
const SPANS: readonly { span: AutomationTriggerHoldForDto; label: () => string }[] = [
  { span: "hour", label: () => t("auto.trig.forHour") },
  { span: "today", label: () => t("auto.trig.forToday") },
  { span: "untilResumed", label: () => t("auto.trig.untilIResume") },
];

export function TriggerHold({
  projectId,
  hold,
  label,
  onRefused,
}: {
  /** The project whose triggers are held, or `null` for every project's. */
  projectId: number | null;
  /** The hold of those triggers in force, or none. */
  hold: AutomationTriggerHoldDto | undefined;
  /** What the press that holds them says. */
  label: string;
  /** A press refused, in a sentence — the caller says it where it says its own. */
  onRefused: (sentence: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const here = useRef<HTMLSpanElement>(null);

  // Escape, or a press anywhere else, closes the menu.
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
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

  const press = async (move: () => Promise<void>) => {
    setOpen(false);
    setBusy(true);
    try {
      await move();
    } catch (err) {
      onRefused(errText(err));
    } finally {
      setBusy(false);
    }
  };

  if (hold !== undefined) {
    return (
      <button type="button" className="btn trighold" disabled={busy} onClick={() => void press(() => resumeTriggers(projectId))}>
        {t("auto.trig.resume")}
      </button>
    );
  }

  return (
    <span className="trighold__at" ref={here}>
      <button
        type="button"
        className="btn trighold trighold--hold"
        aria-haspopup="menu"
        aria-expanded={open}
        disabled={busy}
        onClick={() => setOpen((was) => !was)}
      >
        {label}
      </button>
      {open && (
        <span className="trighold__menu" role="menu">
          {SPANS.map((one) => (
            <button
              key={one.span}
              type="button"
              role="menuitem"
              className="trighold__one"
              onClick={() => void press(() => holdTriggers(projectId, one.span))}
            >
              {one.label()}
            </button>
          ))}
        </span>
      )}
    </span>
  );
}
