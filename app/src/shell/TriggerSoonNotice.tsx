// **The notice a minute before a trigger starts** (`AMB-D-1275`, `AMB-D-1276`): floated over the panes'
// lower right corner, so a pane a trigger is about to put up does not come as a surprise. Only a trigger
// that starts at a set time — an every with no script — is said to start; one on a condition is only
// looked at then, and has nothing to warn about.
//
// Each card says which trigger and whose (its project and automation), and offers the two ways to stop
// it: skipping the start it is about to make, and switching it off. Closing it with the cross writes
// nothing — the start is made as planned — and the same start is not announced again in this window.
// A card goes away on its own once its start is made, skipped or switched off: each of those moves the
// trigger's `nextAt` or takes it off the list.
//
// Where more than one start falls in the same minute, the cards are stacked, soonest at the bottom.
import { useState } from "react";
import type { AutomationTriggerRowDto } from "../bindings/bindings";
import {
  setAutomationTriggerEnabled,
  skipAutomationTriggerNext,
  useTriggersStartingSoon,
} from "../core/automations";
import { errText, t, tf } from "../core/i18n";
import { pushNotice } from "../core/notice";

/** One start, named by its trigger and the time it is due — a skipped start is a new one. */
const startKey = (row: AutomationTriggerRowDto) => `${row.trigger.id}@${row.trigger.nextAt}`;

/** What the card says the start is: the trigger's name, then its project and automation. */
export function startingWhat(row: AutomationTriggerRowDto): string {
  const whose = { project: row.projectName, automation: row.automationName };
  return row.trigger.name.trim() === ""
    ? tf("triggerSoon.whatUnnamed", whose)
    : tf("triggerSoon.what", { trigger: row.trigger.name, ...whose });
}

export function TriggerSoonNotice() {
  const soon = useTriggersStartingSoon();
  // The starts closed in this window. Kept by start rather than by trigger, so the next one is
  // announced again.
  const [closed, setClosed] = useState<ReadonlySet<string>>(new Set());
  // The starts whose skip or switch-off has been pressed and not yet answered.
  const [pressed, setPressed] = useState<ReadonlySet<string>>(new Set());
  const shown = soon
    .filter((row) => !closed.has(startKey(row)))
    .sort((a, b) => Date.parse(b.trigger.nextAt) - Date.parse(a.trigger.nextAt));
  if (shown.length === 0) return null;

  const close = (key: string) => setClosed((was) => new Set(was).add(key));
  const act = (row: AutomationTriggerRowDto, write: (id: number) => Promise<void>) => {
    const key = startKey(row);
    setPressed((was) => new Set(was).add(key));
    write(row.trigger.id)
      .catch((e: unknown) => pushNotice(errText(e)))
      .finally(() => {
        // Closed whatever the answer: a refusal says the start cannot be stopped this way any more,
        // and it is on the toast.
        close(key);
        setPressed((was) => {
          const next = new Set(was);
          next.delete(key);
          return next;
        });
      });
  };

  return (
    <div className="triggersoon">
      {shown.map((row) => {
        const key = startKey(row);
        const busy = pressed.has(key);
        return (
          <div key={key} role="status" className="triggersoon__card">
            <div className="triggersoon__head">
              <b>{t("triggerSoon.title")}</b>
              <button
                type="button"
                className="btn triggersoon__close"
                aria-label={t("triggerSoon.close")}
                title={t("triggerSoon.close")}
                onClick={() => close(key)}
              >
                ×
              </button>
            </div>
            <div className="triggersoon__what">{startingWhat(row)}</div>
            <div className="triggersoon__actions">
              <button
                type="button"
                className="btn triggersoon__action"
                disabled={busy}
                onClick={() => act(row, skipAutomationTriggerNext)}
              >
                {t("triggerSoon.skip")}
              </button>
              <button
                type="button"
                className="btn triggersoon__action"
                disabled={busy}
                onClick={() => act(row, (id) => setAutomationTriggerEnabled(id, false))}
              >
                {t("triggerSoon.off")}
              </button>
            </div>
          </div>
        );
      })}
    </div>
  );
}
