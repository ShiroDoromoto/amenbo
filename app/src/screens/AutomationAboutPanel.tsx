// What the automation itself holds — its name, its notes, whether it is kept out of the way, and the
// one press that takes the whole definition away. Who failures are filed to stands on the build
// screen's "Whole" tab instead (`./AutomationSettings`), and the triggers on the "Roles" tab under the
// role each is aimed at (`./AutomationRoles`), in view without opening anything.
//
// **It opens in the build screen's panel, from "Edit" in the head's "⋯"** (`./AutomationBuildScreen`). What a
// reader opens a definition for is the picture and the spot they are about to fix; everything here is
// reached once — when something is renamed, put away, or is not wanted any more. Stacked under the
// picture it would move further off with every placement; in the panel it is in the same spot however
// long the picture runs.
//
// **The panel's head is the name, and the name is written there** (`AutomationNameField`). A head
// naming the automation over a field holding the same name would say it twice, on top of the build
// screen's own head.
//
// **A field writes when the caret leaves it**, the way the step panel beside it does
// (`./AutomationStepPanel`): there is no Save on this screen, so a definition never carries a change
// that looks made and is not. A refusal is drawn once, at the top, in the words core wrote.
//
// **The ID is shown as the line it goes into.** It is what the terminal names the definition by and it
// never changes, so the panel draws `amenbo automation start <id> --actor human` with a press that
// copies it — what the number is for is read off the command, and no sentence has to say so. It is the
// line as typed: the CLI this build installs (`useCliCommandName`), and the facet, which the CLI
// refuses to go without. The one reading this panel is the person, so it is theirs. A build that
// installs no CLI a reader can run draws no line.
//
// **Archiving is a switch and not an action.** It takes nothing away and stops nothing already
// running (`amenbo_core::ops::automation::update`) — the row goes to the fold at the end of the list —
// so it saves the way the name does, and a switch says by its shape that it turns back.
//
// **Deleting is the opposite, so it goes through the machine's own confirm** and names what goes
// with it. An archived automation takes its runs with it (`AMB-D-1143`), so the confirm names how
// many runs and rounds go — counted before the write, since afterwards there is nothing to count.
// What keeps it from going is said rather than confirmed past: while a run is running or paused the
// press stands disabled with why under it, and one not archived with runs behind it is refused with
// the way to put it away first. Anything else core refuses (`amenbo_core::ops::automation::delete`),
// such as a launch not yet ended, is drawn in core's words.
import { useEffect, useState } from "react";
import { Switch } from "./automationParts";
import { deleteAutomation, editAutomation, fetchAutomationHistory } from "../core/automations";
import { confirmDialog } from "../core/dialog";
import { asTyped } from "../core/keys";
import { errText, t, tf } from "../core/i18n";
import { ErrorNote } from "../components/ErrorNote";
import { useCliCommandName } from "../core/cliCommand";
import type { AutomationDetailDto } from "../bindings/bindings";

/**
 * A box of text that writes when the caret leaves it rather than a letter at a time. The step panel
 * keeps the same one for the same reason (`./AutomationStepPanel`): what is being typed is held
 * here, and a definition re-read underneath — because a step was edited, or another window wrote —
 * puts the stored value back in the box.
 */
function useDraft(value: string): [string, (next: string) => void] {
  const [draft, setDraft] = useState(value);
  useEffect(() => setDraft(value), [value]);
  return [draft, setDraft];
}

/**
 * **The name, as the panel's head.** It writes when the caret leaves it, like every field under it.
 *
 * A blank name is not written: core refuses one, and the box goes back to the stored name rather than
 * drawing that refusal. Any other refusal is drawn under the box, since the head stands outside the
 * body where the panel's refusal is.
 */
export function AutomationNameField({ automation }: { automation: AutomationDetailDto }) {
  const [name, setName] = useDraft(automation.name);
  const [refused, setRefused] = useState<string | null>(null);

  const commit = () => {
    if (name.trim() === "" || name === automation.name) {
      setName(automation.name);
      return;
    }
    setRefused(null);
    editAutomation(automation.id, { name }).catch((e: unknown) => {
      setName(automation.name);
      setRefused(errText(e));
    });
  };

  return (
    <span className="actpanel__titlefield">
      <input
        {...asTyped}
        className="actpanel__titleinput"
        aria-label={t("auto.about.name")}
        value={name}
        onChange={(e) => setName(e.target.value)}
        onBlur={commit}
      />
      {refused !== null && <span className="actpanel__refused" role="alert">{refused}</span>}
    </span>
  );
}

export function AutomationAboutPanel({
  automation,
  onDeleted,
}: {
  automation: AutomationDetailDto;
  /** Where to go once the definition is gone — there is no screen left to stand this one on. */
  onDeleted: () => void;
}) {
  const [notes, setNotes] = useDraft(automation.notes);
  const [refused, setRefused] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const cli = useCliCommandName();
  const command = cli === null ? null : `${cli} automation start ${automation.id} --actor human`;

  const run = (write: Promise<void>): Promise<void> => {
    setRefused(null);
    return write.catch((e: unknown) => setRefused(errText(e)));
  };

  const copy = async () => {
    if (command === null) return;
    try {
      await navigator.clipboard.writeText(command);
      setCopied(true);
      setTimeout(() => setCopied(false), 1200);
    } catch { /* where the clipboard is unavailable, quietly skip */ }
  };

  const running = automation.heldBy.length > 0;

  // Physical, and it takes every step with it — and, archived, every run — so the confirm comes
  // before the write and core's refusal is drawn rather than swallowed as though the definition were
  // already gone.
  const remove = async () => {
    setRefused(null);
    try {
      const history = await fetchAutomationHistory(automation.id);
      if (history.runs > 0 && !automation.archived) {
        setRefused(t("auto.about.removeNotArchived"));
        return;
      }
      const ask = history.runs > 0
        ? tf("auto.about.removeConfirmWithRuns", { runs: history.runs, rounds: history.rounds })
        : t("auto.about.removeConfirm");
      if (!(await confirmDialog(ask))) return;
      await deleteAutomation(automation.id);
      onDeleted();
    } catch (e) {
      setRefused(errText(e));
    }
  };

  return (
    <div className="autostep">
      {refused !== null && <ErrorNote tone="quiet">{refused}</ErrorNote>}

      <label className="autostep__field">
        <span className="autostep__label">{t("auto.about.notes")}</span>
        <textarea
          {...asTyped}
          rows={3}
          placeholder={t("auto.about.notesHint")}
          value={notes}
          onChange={(e) => setNotes(e.target.value)}
          onBlur={() =>
            notes !== automation.notes && void run(editAutomation(automation.id, { notes }))
          }
        />
      </label>

      {command !== null && (
        <div className="autoabout__cli">
          <span className="autostep__label">{t("auto.about.cli")}</span>
          <code className="autoabout__command">{command}</code>
          <button type="button" className="btn" onClick={() => void copy()}>
            {t("auto.about.copy")}
          </button>
          <span className="autoabout__copied" role="status">{copied ? t("auto.about.copied") : ""}</span>
        </div>
      )}

      <label className="switchrow">
        <span>{t("auto.about.archive")}</span>
        <Switch
          checked={automation.archived}
          onChange={(next) => void run(editAutomation(automation.id, { archived: next }))}
        />
      </label>

      <div className="actpanel__foot">
        <button type="button" className="btn btn--danger" disabled={running} onClick={() => void remove()}>
          {t("auto.about.remove")}
        </button>
      </div>
      {running && <p className="autostep__said">{t("auto.about.removeRunning")}</p>}
    </div>
  );
}
