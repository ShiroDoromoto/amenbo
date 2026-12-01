// An action of the built-in that splits by its input, opened (`AMB-D-1234`) — what the action build
// screen draws in place of a picture of steps (`./AutomationActionBuildScreen`).
//
// **Its name and its ways out are the person's, and the rest is Amenbo's.** One such action is made per
// list of values in a project's library, and each value is a way out of it: the step inside leaves by
// the way out named as the value it is handed. So what is written here is the name and the ways out —
// added, renamed and deleted the way an action of one's own has them written (`./automationDeclParts`).
// What it takes in, the step inside and what it does are the built-in's (`AMB-D-969`), so they are read
// here and nothing writes them.
//
// **The fixed ways out come after the values, with no "⋯"**: the one for a value no way out is named
// as, which Amenbo puts on and core keeps last, then the error way out every action carries. A row with
// nothing to open says it cannot be changed, and one line under the list says which rows those are.
//
// **What is written goes to the draft, and the head's "Save" makes it the next version**, as on any
// action: a run going on keeps leaving by the ways out of the version it was launched on
// (`AMB-D-1015`, `AMB-D-1219`). A way out renamed keeps the lines drawn from it, and one deleted takes
// them with it — core follows both, so nothing here does.
import type { ReactNode } from "react";
import { declareAutomationExit, editAutomationAction } from "../core/automations";
import { builtinDoes, builtinWord } from "../core/builtinWords";
import { t, tf } from "../core/i18n";
import { asTyped } from "../core/keys";
import { DeclItem, DeclSec, ExitEdit, PortChip, Sec } from "./automationDeclParts";
import { ERROR_EXIT, SPLIT_BY_VALUE, UNMATCHED } from "./automationLayout";
import { ExitMark } from "./automationParts";
import { useDraft, type Run } from "./automationPanel";
import type { AutomationActionDetailDto } from "../bindings/bindings";

/** The built-in's own name, in the screen's language — what the head says this action is made of. */
export function valueSplitKind(): string {
  return tf("auto.split.kind", { name: t("auto.bi.splitByValue.name") });
}

/** The action's name, as the box it is typed in. It writes when the caret leaves, as every field does.
 *  It stands alone under its heading, one line high: not the row-filling name of a declaration, whose
 *  flex basis would turn into a height in this column. */
function NameField({ action, run }: { action: AutomationActionDetailDto; run: Run }) {
  const [name, setName] = useDraft(action.name);
  return (
    <Sec title={t("auto.actions.name")}>
      <input
        {...asTyped}
        className="actsplit__name"
        aria-label={t("auto.actions.name")}
        value={name}
        onChange={(e) => setName(e.target.value)}
        onBlur={() => {
          // An action keeps a name: emptied, it goes back to the one it had.
          const now = name.trim();
          if (now === "") setName(action.name);
          else if (now !== action.name) void run(editAutomationAction(action.id, { name: now }));
        }}
      />
    </Sec>
  );
}

export function AutomationValueSplit({
  action,
  run,
  placedOn,
}: {
  action: AutomationActionDetailDto;
  /** The screen's one runner, so a refusal lands where every other one does. */
  run: Run;
  /** The automations it is placed on, as the build screen names them. */
  placedOn: ReactNode;
}) {
  const values = action.exits.filter((one) => one.name !== ERROR_EXIT && one.name !== UNMATCHED);
  return (
    <div className="autostep actsplit">
      <p className="actdecl__does">{builtinDoes(SPLIT_BY_VALUE)}</p>
      <NameField action={action} run={run} />
      <Sec title={t("auto.step.inputs")}>
        <div className="actdecl__chips">
          {action.inputs.map((one) => (
            <PortChip key={one.name} port={{ ...one, name: builtinWord(SPLIT_BY_VALUE, one.name) }} />
          ))}
        </div>
      </Sec>
      <DeclSec
        title={t("auto.step.exits")}
        what={t("auto.split.valueName")}
        kinds={null}
        onAdd={(declared) => run(declareAutomationExit("action", action.id, declared))}
      >
        {values.map((one) => (
          <DeclItem
            key={one.id}
            className="autoexit"
            edit={<ExitEdit owner="action" ownerId={action.id} exit={one} run={run} />}
          >
            <ExitMark name={one.name} />
          </DeclItem>
        ))}
        {/* Amenbo's own, after the values and before the error one: core keeps it last among them and
            refuses to rename, move or delete it, so nothing here opens on it. */}
        <DeclItem className="autoexit autoexit--fixed">
          <ExitMark name={UNMATCHED} builtin={SPLIT_BY_VALUE} />
        </DeclItem>
        <DeclItem className="autoexit autoexit--error">
          <ExitMark name={ERROR_EXIT} />
        </DeclItem>
      </DeclSec>
      <p className="actsplit__fixed">
        {tf("auto.split.fixed", { unmatched: builtinWord(SPLIT_BY_VALUE, UNMATCHED) })}
      </p>
      <Sec title={t("auto.act.placedOn")}>{placedOn}</Sec>
    </div>
  );
}
