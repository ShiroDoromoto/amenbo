// **While every project's triggers are held, a band under the workspace's bar says so** (`AMB-D-1275`).
// A hold is easy to forget, and a reader who has forgotten it is left wondering why nothing starts. It
// says until when, how many triggers had their condition met while held, what resuming does with them,
// and carries the one press that resumes them now.
//
// Every figure is core's, read from the same list `automation trigger-list` prints (`AMB-D-1277`): the
// hold (`allProjectsHold`) and the triggers met while it held (`tally.metWhileHeld`). Nothing here
// counts them again. A hold made at the terminal is the one this reads back, because it is the store's.
import { useState } from "react";
import { resumeTriggers } from "../core/automations";
import { errText, t, tf } from "../core/i18n";
import { untilWords } from "./triggerWords";
import type { AutomationTriggerListDto } from "../bindings/bindings";

export function TriggerHoldBanner({ list }: { list: AutomationTriggerListDto | null }) {
  const [busy, setBusy] = useState(false);
  const [refused, setRefused] = useState<string | null>(null);

  const hold = list?.allProjectsHold;
  if (list === null || hold === undefined) return null;

  const resume = async () => {
    setRefused(null);
    setBusy(true);
    try {
      await resumeTriggers(null);
    } catch (err) {
      setRefused(errText(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="trighold" role="status">
      <div className="trighold__words">
        <b className="trighold__head">{tf("auto.trig.heldHead", { until: untilWords(hold.until, new Date()) })}</b>
        <span className="trighold__met">{tf("auto.trig.heldMet", { n: list.tally.metWhileHeld })}</span>
        <span className="trighold__lead">{t("auto.trig.heldLead")}</span>
        {refused !== null && <span className="trighold__refused" role="alert">{refused}</span>}
      </div>
      <button type="button" className="btn trighold__resume" disabled={busy} onClick={() => void resume()}>
        {t("auto.trig.resumeNow")}
      </button>
    </div>
  );
}
