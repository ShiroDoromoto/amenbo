// One library action, opened — the screen its steps are built in (`AMB-T-5315`).
//
// **It is the automation build screen one layer down** (`AMB-D-949`). There the boxes are the actions
// placed on an automation; here they are the steps inside one action, and one step is one terminal.
// The picture, the panel and the add dialog are the same three (`./AutomationPicture`,
// `./AutomationActionStepPanel`, `./AutomationStepAdd`), handed this picture instead of that one.
//
// **There is no start press.** What is started is an automation, and an action is what one places —
// so what this screen has in that spot is the action's own name, its reach, and what a rewrite here
// reaches: every automation that places it. What it is for is written in the panel "Edit" opens, the
// way the automation's notes are (`./AutomationAboutPanel`), and like them it reaches no launch
// (`AMB-D-952`).
//
// **A step is added here, or put in on a line.** The `+` on a line is the road that leaves nothing
// pointing at nothing — but a picture has no line until two boxes are joined, so the press above it
// adds a step on its own: the first one, which an empty action takes as the step a placement opens
// (`../core/automations`), and every later one a reader then says what leads to with the way out's
// own pulldown (`./AutomationActionStepPanel`).
//
// **The head is the action, and the picture is the rest** (`AMB-T-5369`, `AMB-T-5526`). The head
// carries the name, its reach and how far a rewrite carries, and the one press that opens the action
// itself in the panel — what it is for is read there and on the list, not repeated over the picture.
// The input and the output are frames over and under the picture of the steps, named "takes in" and
// "exit", so the screen reads top to bottom as what comes in, what is done with it and what goes out
// without a line saying so. Pressing "Edit", either frame or a step opens that one in the panel to
// the right of the picture rather than stacked under it: a picture that runs
// long would otherwise carry a low step's contents off the bottom of the window, and the press would
// show nothing. The panel stands in the shell's right-pane column, where the board's detail does
// (`../shell/paneSlot`), so it scrolls on its own and is as tall as the window lets it be.
//
// **It is written wherever it is opened** (`AMB-D-992`): a global action opened from a project's
// automation is the same action the library lists, and whether it can be changed is its own — not the
// screen's it was reached from.
//
// **An action a run is going on is written all the same** (`AMB-D-1015`). A run of an automation
// placing it goes on from the saved version of that automation it points at (`AMB-D-1219`), and what
// is saved here reaches it only once its placement is moved to the new version and the automation
// saved: the run moves to that saved version when it comes back to its entry. Those runs are named
// over the picture with the version of their automation each is on and the way to each one's pane
// (`./AutomationHeldBy`).
//
// **A built-in's action is read as its definition** (`./AutomationBuiltinScreen`). Its rows are Amenbo's
// own and core refuses every edit of them (`AMB-D-964`), so a box on a picture opening one lands on the
// screen that draws what it does rather than on steps nobody can change. **The split by its input is the
// one exception** (`AMB-D-1234`): a person names each action of it and writes its ways out, so it keeps
// this screen's head — what is saved, "Save" and "Discard changes" — and draws its name and ways out
// where the picture would be (`./AutomationValueSplit`). The step inside stays Amenbo's, so there is no
// picture of it and no "Edit".
//
// **Which step is pressed is the screen's, not the picture's**, for the automation screen's reason:
// the picture marks that box and the panel draws that step, so it is held where both can see it. A
// step that is deleted takes the panel's selection with it.
//
// **The head says what is saved** (`./AutomationSaved`, `AMB-D-1005`): nothing yet, changes not
// saved, or the version saved last and when. A write still marks the field it came from.
//
// **What the screen writes goes to the action's draft, and "Save" makes it the next version**
// (`amenbo_core::ops::automation::action_save`), the way the automation's build screen does
// (`./AutomationBuildScreen`). "Discard changes" puts the draft back as the newest version holds it
// (`AMB-D-961`). Save asks only what the action answers for on its own, and while there is something
// unsaved its reasons are listed under the head; one about a step opens that step. Neither press is
// held down by a run going on an automation placing the action (`AMB-D-1015`). A built-in reaches here
// only as an action of the split by its input, which has both, since its ways out are saved as versions.
import { useLayoutEffect, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { AutomationActionDeclaresPanel } from "./AutomationActionDeclaresPanel";
import { AutomationActionStepPanel } from "./AutomationActionStepPanel";
import { AutomationBuiltinScreen } from "./AutomationBuiltinScreen";
import { AutomationHeldBy } from "./AutomationHeldBy";
import { useSaved } from "./AutomationSaved";
import { ReachChip, usedCount } from "./automationParts";
import { AutomationPicture } from "./AutomationPicture";
import { AutomationStepAdd, type AddTarget } from "./AutomationStepAdd";
import { AutomationValueSplit, valueSplitKind } from "./AutomationValueSplit";
import {
  discardAutomationAction,
  editAutomationAction,
  editAutomationStep,
  saveAutomationAction,
  useAutomationAction,
} from "../core/automations";
import { confirmDialog } from "../core/dialog";
import type { WhereTo } from "./automationParts";
import { actionGraph, SPLIT_BY_VALUE } from "./automationLayout";
import { errSentence, errText, t, tf } from "../core/i18n";
import { asTyped } from "../core/keys";
import { ErrorNote } from "../components/ErrorNote";
import { Icon } from "../components/Icon";
import { usePaneSlot } from "../shell/paneSlot";
import { useDraft, type Run } from "./automationPanel";
import { Sec } from "./automationDeclParts";
import type { AutomationActionDetailDto, AutomationPlacedOnDto } from "../bindings/bindings";

/** Where a step put in on a line goes: after which way out of which step, and before which. */
function whereTo(action: AutomationActionDetailDto | null, target: AddTarget): WhereTo {
  if ("fromId" in target) {
    const from = action?.steps.find((one) => one.id === target.fromId);
    return { box: from?.name ?? "", exit: target.exitName };
  }
  if (!("edgeId" in target)) return null;
  const edge = action?.edges.find((one) => one.id === target.edgeId);
  const from = action?.steps.find((one) => one.id === edge?.fromId);
  const to = action?.steps.find((one) => one.id === edge?.toId);
  return { box: from?.name ?? "", exit: edge?.exitName, next: to?.name };
}

/**
 * **What one automation stands on**: the versions its placements use, and, where any is older than
 * the newest saved one, which that is — so after a save the reader sees which automations still run
 * the old one. Nothing where none of its placements stands on a version.
 */
function placedVersions(one: AutomationPlacedOnDto, latest: number | undefined): string | null {
  if (one.versions.length === 0) return null;
  const used = one.versions.map((version) => tf("auto.place.version", { version })).join(", ");
  if (latest === undefined) return used;
  const behind = one.versions.some((version) => version < latest);
  return `${used} · ${behind ? tf("auto.place.versionNewest", { version: latest }) : t("auto.place.versionLatest")}`;
}

/**
 * **The automations this action is placed on, by name**, each with the versions it uses — each one
 * where a rewrite here lands once it is saved and its placement moved on, and each a press that goes to
 * its build screen. The names say what "used by two" would leave the reader to go and find.
 */
function PlacedOn({
  placedOn,
  latest,
  onGoTo,
}: {
  placedOn: AutomationPlacedOnDto[];
  /** The newest saved version, which each automation's versions are told against. */
  latest: number | undefined;
  onGoTo?: (project: number, automation: number) => void;
}) {
  if (placedOn.length === 0) return <span className="autostep__label">{t("auto.actions.unused")}</span>;
  return (
    <div className="actplaced">
      {placedOn.map((one) => {
        const versions = placedVersions(one, latest);
        const label = (
          <>
            {one.name}
            {versions !== null && <span className="actplaced__ver"> {versions}</span>}
          </>
        );
        return onGoTo === undefined ? (
          <span key={one.id} className="actplaced__one">
            {label}
          </span>
        ) : (
          <button
            key={one.id}
            type="button"
            className="actplaced__one actplaced__one--go"
            onClick={() => onGoTo(one.project, one.id)}
          >
            {label}
            <span aria-hidden="true"> ↗</span>
          </button>
        );
      })}
    </div>
  );
}

/** The panel's head as the box its name is typed in. It writes when the caret leaves, as every field does. */
function TitleInput({
  title,
  label,
  onRename,
}: {
  title: string;
  label: string;
  onRename: (to: string) => void;
}) {
  const [name, setName] = useDraft(title);
  return (
    <input
      {...asTyped}
      className="actpanel__titlein"
      aria-label={tf("auto.act.nameOf", { place: label })}
      value={name}
      onChange={(e) => setName(e.target.value)}
      onBlur={() => name.trim() !== "" && name !== title && onRename(name)}
    />
  );
}

/**
 * The panel to the right of the picture: a head that names what it shows, and a way to close. It is
 * drawn into the shell's right-pane column, and in place where there is no shell to lend one.
 * The automation's build screen opens the same one beside its own picture (`./AutomationBuildScreen`).
 */
export function Panel({
  place,
  title,
  onRename,
  onClose,
  children,
}: {
  place: string;
  /** What the panel shows — a name, or the field that writes one where the name is changed here. */
  title: ReactNode;
  /** Write a new name for what the panel shows. Given, the head's title — which is then the name as
   *  text — is the box it is typed in, so the name is not asked for again as a field under it. */
  onRename?: (to: string) => void;
  onClose: () => void;
  children: ReactNode;
}) {
  const pane = usePaneSlot();
  // **A panel opens at its head** (`AMB-T-5676`). The column it is drawn into is one scroll that
  // outlives the panel in it, so one opened after another would stand wherever the reader had scrolled
  // the last one to — past its target and its search, on a long one. Asked again once the column is
  // there, which is the render after the claim.
  const slot = pane?.slot ?? null;
  useLayoutEffect(() => {
    if (slot !== null) slot.scrollTop = 0;
  }, [slot]);
  const panel = (
    <aside className="actpanel">
      <div className="actpanel__head">
        <span className="actbuild__sec">{place}</span>
        {onRename === undefined ? (
          <span className="actpanel__title">{title}</span>
        ) : (
          <TitleInput
            key={String(title)}
            title={String(title)}
            label={place}
            onRename={onRename}
          />
        )}
        <button
          type="button"
          className="actpanel__close"
          aria-label={t("auto.act.close")}
          onClick={onClose}
        >
          <Icon name="close" />
        </button>
      </div>
      <div className="actpanel__body">{children}</div>
    </aside>
  );
  if (pane === null) return panel;
  // The column is drawn on the render after the claim, so the first render has nowhere to go yet.
  return pane.slot && createPortal(panel, pane.slot);
}

export function AutomationActionBuildScreen({
  id,
  openingStep,
  onBack,
  onGoToRun,
  onGoToAutomation,
  backLabel,
  headLead,
  headEnd,
}: {
  id: number;
  /** The step to arrive with pressed — the one a reason the automation cannot start for is about,
   *  sent here from that automation's build screen (`./AutomationBuildScreen`). */
  openingStep?: number;
  /** Go back. Absent, the head has no back: the screen is left by a way its caller draws
   *  (`./AutomationActionOver`, while the action is still being made). */
  onBack?: () => void;
  /** What the back is called — the list's by default, the automation's where it is opened over one
   *  (`./AutomationActionOver`). */
  backLabel?: string;
  /** What stands between the back and the name — where the action is opened from. */
  headLead?: ReactNode;
  /** A press at the far end of the head, after "Edit". */
  headEnd?: ReactNode;
  /** Go to the pane a run going on this action is drawn in. */
  onGoToRun?: (project: number, run: number, launch?: number | null) => void;
  /** Go to the build screen of an automation this action is placed on. Absent, the names are read
   *  and not pressed. */
  onGoToAutomation?: (project: number, automation: number) => void;
}) {
  const action = useAutomationAction(id);
  // What the panel is showing: a pressed step, the action itself, its input or its output — or
  // nothing, until one is pressed. An action opens on the picture, and a place picked for the reader
  // would be one they did not choose. The one exception is a step they chose elsewhere: the one a
  // reason on the automation's build screen was about, pressed there.
  const [step, setStep] = useState<number | null>(openingStep ?? null);
  const [part, setPart] = useState<"about" | "in" | "out" | null>(null);
  // Where the dialog that writes a step is about to put one, while it is open.
  const [adding, setAdding] = useState<AddTarget | null>(null);
  const [refused, setRefused] = useState<string | null>(null);
  const [note, setNote] = useDraft(action?.note ?? "");
  const saved = useSaved(action === null ? null : { saved: action.saved, unsaved: action.unsaved });
  const [keeping, setKeeping] = useState(false);
  const [keepRefused, setKeepRefused] = useState<string | null>(null);
  const keep = async (write: () => Promise<void>) => {
    setKeeping(true);
    setKeepRefused(null);
    try {
      await write();
    } catch (e) {
      setKeepRefused(errText(e));
    } finally {
      setKeeping(false);
    }
  };
  const save = () => void keep(() => saveAutomationAction(id));
  const discard = async () => {
    const version = action?.saved?.version;
    if (version === undefined) return;
    if (!(await confirmDialog(tf("auto.saved.discardConfirm", { version })))) return;
    await keep(() => discardAutomationAction(id));
  };
  // Listed only while there is something to save: an action with nothing unsaved has nothing the
  // reasons would hold back.
  const saveBlocks = action?.unsaved === true ? action.saveBlocks : [];

  const run: Run = (write) => {
    setRefused(null);
    return Promise.resolve(write)
      .then(() => true)
      .catch((e: unknown) => {
        setRefused(errText(e));
        return false;
      });
  };

  const pickBox = (box: number | null) => {
    setPart(null);
    setStep(box);
  };
  const pickPart = (one: "about" | "in" | "out") => {
    setStep(null);
    setPart(part === one ? null : one);
  };
  const pressed = action?.steps.find((one) => one.id === step) ?? null;
  const partPlace = {
    about: t("auto.act.aboutPlace"),
    in: t("auto.pic.actionIn"),
    out: t("auto.pic.actionOut"),
  };

  // An action of the split by its input is written here, its name and ways out; any other built-in is
  // read as its definition.
  const splits = action?.builtin === SPLIT_BY_VALUE;
  if (action?.builtin !== undefined && !splits) {
    return (
      <AutomationBuiltinScreen
        builtinKey={action.builtin}
        onBack={onBack}
        backLabel={backLabel}
        headLead={headLead}
        headEnd={headEnd}
      />
    );
  }

  return (
    <div className="actbuild" {...saved.capture}>
      <div className="actbuild__head actbuild__head--wraps">
        {onBack !== undefined && (
          <button type="button" className="btn" onClick={onBack}>
            <Icon name="chevronLeft" /> {backLabel ?? t("auto.build.back")}
          </button>
        )}
        {headLead}
        <span className="actbuild__name">{action?.name ?? ""}</span>
        {action !== null && (
          <>
            {splits && (
              <span className="actscope actscope--builtin">
                <em aria-hidden="true" />
                {valueSplitKind()}
              </span>
            )}
            <ReachChip global={action.global} />
            <span className="actdecl__used">{usedCount(action.usedBy)}</span>
            {saved.head}
          </>
        )}
        <span className="actbuild__presses">
          {action !== null && (
            <>
              <button
                type="button"
                className="btn"
                disabled={!action.unsaved || saveBlocks.length > 0 || keeping}
                onClick={save}
              >
                {t("auto.saved.save")}
              </button>
              <button
                type="button"
                className="btn"
                disabled={action.saved === undefined || !action.unsaved || keeping}
                onClick={() => void discard()}
              >
                {t("auto.saved.discard")}
              </button>
              {!splits && (
                <button
                  type="button"
                  className={part === "about" ? "btn btn--on" : "btn"}
                  aria-pressed={part === "about"}
                  onClick={() => pickPart("about")}
                >
                  {t("auto.act.edit")}
                </button>
              )}
            </>
          )}
          {headEnd}
        </span>
      </div>

      {(saveBlocks.length > 0 || keepRefused !== null) && (
        <div className="autolaunch">
          {saveBlocks.length > 0 && (
            <>
              <div className="autolaunch__head">{t("auto.saved.blocked")}</div>
              <ul className="autolaunch__blocks">
                {saveBlocks.map((block, nth) => {
                  // A reason about one step opens that step, the way pressing its box does. The step
                  // inside a split by its input is Amenbo's and is not drawn, so nothing opens it.
                  const inside = splits
                    ? undefined
                    : action?.steps.find((one) => String(one.id) === block.fields.inside_step);
                  return (
                    <li key={`${block.code}-${nth}`}>
                      {inside === undefined ? (
                        errSentence(block)
                      ) : (
                        <button
                          type="button"
                          className="autolaunch__go"
                          data-see={t("auto.launch.see")}
                          title={t("auto.launch.see")}
                          onClick={() => pickBox(inside.id)}
                        >
                          {errSentence(block)}
                        </button>
                      )}
                    </li>
                  );
                })}
              </ul>
            </>
          )}
          {keepRefused !== null && <div className="autolaunch__refused">{keepRefused}</div>}
        </div>
      )}

      {refused !== null && <ErrorNote tone="quiet">{refused}</ErrorNote>}

      {action !== null && <AutomationHeldBy runs={action.heldBy} withAutomation onGoToRun={onGoToRun} />}

      {action !== null && splits && (
        <AutomationValueSplit
          action={action}
          run={run}
          placedOn={
            <PlacedOn placedOn={action.placedOn} latest={action.saved?.version} onGoTo={onGoToAutomation} />
          }
        />
      )}

      {!splits && (
        <>
          <div className="actbuild__canvashead">
            <span className="actbuild__sec">{t("auto.act.stepsPlace")}</span>
            {action !== null && action.steps.length > 0 && (
              <button
                type="button"
                className="btn"
                onClick={() => setAdding({ picture: "action", actionId: action.id })}
              >
                {t("auto.act.stepAdd")}
              </button>
            )}
          </div>
          <div className="actbuild__canvas">
            <AutomationPicture
              graph={actionGraph(action)}
              insertLabel={t("auto.act.insert")}
              selectedBoxId={step ?? undefined}
              onPickBox={pickBox}
              onInsert={(edgeId) => setAdding({ picture: "action", edgeId })}
              onOpenExit={({ boxId, exitName }) => setAdding({ picture: "action", fromId: boxId, exitName })}
              selectedPart={part === "in" || part === "out" ? part : undefined}
              onPickPart={pickPart}
            />
            {action !== null && action.steps.length === 0 && (
              <button
                type="button"
                className="btn btn--primary"
                onClick={() => setAdding({ picture: "action", actionId: action.id })}
              >
                {t("auto.act.firstStep")}
              </button>
            )}
          </div>

          {action !== null && part !== null && (
            <Panel
              // Each part, and each step below, is its own panel, and opens at its head.
              key={part}
              place={partPlace[part]}
              title={action.name}
              onRename={
                part === "about" ? (to) => void run(editAutomationAction(action.id, { name: to })) : undefined
              }
              onClose={() => setPart(null)}
            >
              {part === "about" ? (
                <>
                  <Sec title={t("auto.actions.note")}>
                    <textarea
                      {...asTyped}
                      rows={3}
                      aria-label={t("auto.actions.note")}
                      placeholder={t("auto.actions.notePlaceholder")}
                      value={note}
                      onChange={(e) => setNote(e.target.value)}
                      onBlur={() =>
                        note !== action.note && void run(editAutomationAction(action.id, { note }))
                      }
                    />
                  </Sec>
                  <div className="autostep__pair">
                    <span className="autostep__label">{t("auto.actions.reach")}</span>
                    <span>
                      <ReachChip global={action.global} />
                    </span>
                  </div>
                  <div className="autostep__pair">
                    <span className="autostep__label">{t("auto.actions.oneAtATime")}</span>
                    <span>
                      <button
                        type="button"
                        className={action.oneAtATime ? "autogive__tog autogive__tog--on" : "autogive__tog"}
                        aria-pressed={action.oneAtATime}
                        onClick={() =>
                          void run(editAutomationAction(action.id, { oneAtATime: !action.oneAtATime }))
                        }
                      >
                        {t("auto.actions.oneAtATimeWait")}
                      </button>
                    </span>
                  </div>
                  <Sec title={t("auto.act.placedOn")}>
                    <PlacedOn placedOn={action.placedOn} latest={action.saved?.version} onGoTo={onGoToAutomation} />
                  </Sec>
                </>
              ) : (
                <AutomationActionDeclaresPanel action={action} part={part} run={run} />
              )}
            </Panel>
          )}

          {pressed !== null && part === null && (
            <Panel
              key={pressed.id}
              place={t("auto.act.step")}
              title={pressed.name}
              onRename={(to) => void run(editAutomationStep(pressed.id, { name: to }))}
              onClose={() => setStep(null)}
            >
              <AutomationActionStepPanel
                action={action}
                stepId={step}
                onRemoved={() => setStep(null)}
                onPutNext={(exitName) => {
                  if (step !== null) setAdding({ picture: "action", fromId: step, exitName });
                }}
              />
            </Panel>
          )}
        </>
      )}

      {adding !== null && (
        <AutomationStepAdd
          into={adding}
          where={whereTo(action, adding)}
          onClose={() => setAdding(null)}
        />
      )}
      {saved.marks}
    </div>
  );
}
