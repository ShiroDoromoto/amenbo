// StepBadge — who carries a step out, as the badge after or before its name says it.
//
// A step is carried out one of three ways: by an agent (`ai`), by a program (`script`, `AMB-D-1016`)
// or by Amenbo itself (`builtin`, `AMB-D-964`). The AI's badge is filled in the AI's colour, with the
// small corners that keep it apart from the round "auto" pill over a run's pane; the other two are
// outlines, and stand out less. A clean room is a switch on an AI's step and not a fourth way
// (`AMB-D-1227`), so it adds a lock to the AI's badge and leaves its colour as it is.
//
// What the badge says is the run's or the definition's own value, never what an agent said of itself
// (`AMB-D-858`).

import type { AutomationRunCardDto } from "../bindings/bindings";
import { t } from "../core/i18n";

/** Who carries a step out. */
export type StepBy = NonNullable<AutomationRunCardDto["stepBy"]>;

/** The badge of a step carried out `by`, with the lock of a clean room where `cleanRoom`. */
export function StepBadge({ by, cleanRoom = false }: { by: StepBy; cleanRoom?: boolean }) {
  if (by === "script") return <span className="stepbadge stepbadge--script">{t("auto.step.byScript")}</span>;
  if (by === "builtin") return <span className="stepbadge stepbadge--builtin">{t("auto.actions.reachBuiltin")}</span>;
  if (!cleanRoom) return <span className="stepbadge stepbadge--ai">{t("auto.step.byAi")}</span>;
  return (
    <span className="stepbadge stepbadge--ai stepbadge--clean" title={t("auto.step.cleanRoom")}>
      {t("auto.step.byAi")}
      <svg viewBox="0 0 12 12" aria-hidden="true">
        <rect x="2" y="5.5" width="8" height="5.5" rx="1" fill="currentColor" />
        <path d="M4 5.5V4a2 2 0 0 1 4 0v1.5" fill="none" stroke="currentColor" strokeWidth="1.4" />
      </svg>
    </span>
  );
}
