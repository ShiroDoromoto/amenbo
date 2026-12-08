// One automation, opened — the screen it is built and started from.
//
// **It is laid out the way an action's build screen is** (`./AutomationActionBuildScreen`): a head
// with the way back and the name, a band over the picture, and the picture with a panel pinned to its
// right. The two screens are one move a layer apart (`AMB-D-949`), and a reader going between them
// should not have to learn a second arrangement.
//
// **Two places, each named on the screen**: "how it works", the picked role's round drawn from its
// waiting tasks — or, for a role started by a trigger, from the triggers aimed at it (`AMB-D-1127`) —
// with no entry common to the automation (`./AutomationPicture`, `AMB-D-1123`), which
// stands under the picked role's cards and the triggers aimed at it; and
// "placement", what the pressed spot holds (`./AutomationStepPanel`), which is the panel's reading of
// a press on a box. The press that starts a run is not a place of its
// own: it stands at the far end of the head (`AMB-T-5523`).
//
// **Everything else the screen asks is the panel too.** A `+` on a line, the press at the end of a way
// out nothing has been decided for (`AMB-D-1003`), or the press that gives a role started by a trigger
// its start, opens the library in it (`./AutomationLibraryPanel`); "Edit" in the head's "⋯" opens the
// definition's own name, notes and archiving, with the press that deletes it
// (`./AutomationAboutPanel`). They are one panel rather than four places stacked under the picture: a
// picture that runs long would push whatever is under it off the bottom of the window, and the panel
// stands where the reader is looking however far they scrolled. Only the picture scrolls.
//
// **The head leads with the automation's ID**, as the list's rows do: it is what the terminal names
// the definition by, and it does not change when the name does.
//
// **A dialog opens for one thing only: making an action on the spot** (`./AutomationActionMake`).
// Picking one off the shelf is done beside the picture, where the line it goes on can still be seen.
// The dialog asks a name and a library under the same small picture of where it goes, puts the
// empty action there, and that action's own build screen opens over this one, where its inside is
// built (`AMB-D-956`). The name the library's box was searched with comes along as the name typed.
//
// **An action opened from here stands over the automation** (`./AutomationActionOver`, `AMB-D-1004`)
// — made on the spot, or opened from a box's panel. Its back lands here with the box holding it
// pressed, and its "open full screen" is the one press that goes to the action's own screen.
//
// **What stands on the picture is a placement of a library action** (`AMB-D-949`). Nothing here
// writes a step: a step is inside the action, and the screen that draws those is the action's own.
//
// **The delete takes the screen with it**, so the press hands back the same way out the "back"
// button does: there is no definition left for this screen to be drawn from.
//
// **An automation a run is going on is written all the same** (`AMB-D-1015`). The run goes on from
// the saved version it points at (`AMB-D-1219`), and what is saved here is the version it moves to
// when it comes back to its entry.
// The runs going on it are named over the picture with the version each is on, the one it switches
// to, the way to each one's pane and the presses that pause or end it (`./AutomationHeldBy`).
//
// **What the panel shows is the screen's, not the picture's.** The picture marks the pressed box and
// the panel draws it, so it is held where both can see it, and the panel hands it back when the spot
// it was drawn from is taken off.
//
// **The start press refuses, the build place never does.** Building is always half-finished — a step
// with no way onward, an input nobody has wired — and every one of those is written to the draft
// (`amenbo_core::ops::automation`). What is unfinished only matters at the moment somebody is about
// to be let down by it, which is at the press: it cannot be pressed while there is a reason, and the
// reasons are listed under the head only then. Whether it can be started is said once, by the button,
// rather than again by a badge and a heading beside it.
//
// **Saving is the other press that refuses** (`amenbo_core::ops::automation::save`). What the screen
// writes goes to the draft, and "Save" makes it the automation's next version; "Discard changes" puts
// the draft back as the newest version holds it. Save asks the launch check without this machine's
// agents and models, so its reasons are the detail's own (`saveBlocks`) rather than the start press's.
// They are listed under the head while there is something unsaved, each line opening what it is
// about the way the start's do, and a reason the start's list shares is not said twice. Neither press
// is held down by a run going on it (`AMB-D-1015`). A box only the draft held is gone after a discard,
// and its panel with it: the panel is drawn from the box it was pressed on.
//
// **"Export" writes the newest saved version out as one file**, with the actions it places
// (`amenbo_core::ops::automation_export`). What is being written on the draft is not in it, so the
// press stands only once there is a saved version, and its refusal is drawn where the save's is.
//
// **The head's presses are "Discard changes", "Save", "Test run" and "Start"** (`AMB-D-1265`), in that
// order; "Export" and "Edit" go in the "⋯" at its far end, the way a role's own "⋯" holds what is
// pressed less often.
//
// **Changes not saved are made hard to miss** (`AMB-D-1265`), since "Start" goes with the saved
// version (`AMB-D-1219`) and a change left unsaved is not in the run. While there are any, "Save"
// turns yellow, the head's frame does too, a badge beside the saved state says how many — a role
// holding some counts one, and what is on no role counts one more — and a "●" stands after each tab
// and role they are on. Which roles those are, and whether some is on none, is core's
// (`amenbo_core::ops::automation::unsaved_parts`); a number still held here (`useHeldNumbers`) is added
// to its role, or, the run limit, to the whole.
//
// **"Start" with changes not saved asks first**: save and start, start without saving — on the version
// saved last — or neither. A save refused starts nothing, and its reason is drawn where the save's
// always is. An automation never saved cannot be started at all, so it is never asked; nor is a test
// run, which walks the draft.
//
// **The press can still be refused, and its refusal is drawn where the reasons are.** Two things move
// between the screen being drawn and the button being pressed — the machine, and whether the
// workspace is standing — and core raises both as a sentence rather than as a reason on the list
// (`amenbo_core::ops::automation_run::launch`). A run that took no lane is not a refusal: it says so
// and waits.
//
// **The list of reasons is read, not worked out here** (`../core/automations`). It was worked out
// here once, beside core's own, and the two disagreed on five points — so the screen could say an
// automation was ready and the press then refuse it (`AMB-T-5272`).
//
// **A closed workspace is not on the list.** It is not about the definition and stops being true the
// moment a window opens, so the press refuses it — before the launch is sent, with the way to the
// workspace beside the line (`../components/StartAutomation`, `AMB-T-5590`) — rather than the build
// screen drawing it among things somebody has to go and fix. Core refuses it as well
// (`amenbo_core::ops::automation_run::launch`), for one that closes while the launch is on its way.
// Whether it is standing is handed down from the shell, which is the one place that knows which
// window holds it.
//
// **A test run is stepped through beside the picture** (`./AutomationTestPane`, `AMB-T-5804`). Its
// press stands beside the start, held down by the same check, since core refuses a test run where it
// would refuse a launch — all but one reason: a definition never saved holds the start down and not
// the test, which saves the draft as a version it does not keep and walks that (`AMB-D-1219`). While
// it is open the panel is the test's and the picture marks the box of the step it stands on; pressing
// a box leaves it for that box's panel, as any other panel is left.
//
// **Under the head, two tabs: "Roles" and "Whole"** (`AMB-D-1265`). An automation with many roles
// listed each role's headcount and triggers in one column beside the picture, and the screen ran long;
// so what is one role's is shown one role at a time, and what is across the roles on a tab of its own.
// The screen opens on "Roles".
//
// **The "Roles" tab** (`./AutomationRoles`): the roles down the left, each with how many it has, and
// the press that adds one; beside them the head of the one picked, its three cards — how its round
// starts, how many it has, and the agent and model its steps fall back to (`AMB-D-960`), which opens
// the table of every step's (`./AutomationRoleCarriers`) — the triggers aimed at it, and the picture of
// how it works. Pressing a trigger, or adding one aimed at the role, opens its card there in place of
// the role's (`./AutomationTrigger`), until the card is closed or a role is picked on the left.
//
// **The "Whole" tab** holds only what is across the roles: the table of roles — a press on a row picks
// that role on the "Roles" tab — with the triggers aimed at no role under it, and down the right the
// most runs that go at once and who a failed round is filed to (`./AutomationSettings`). Everything on
// both tabs is written to the draft, or to the settings kept apart from it, like the rest.
//
// **The head says what is saved** (`./AutomationSaved`, `AMB-D-1005`): nothing yet, or the version
// saved last and when, with the badge of how many changes are not saved beside it. A write still marks
// the field it came from.
import { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { AutomationAboutPanel, AutomationNameField } from "./AutomationAboutPanel";
import { Panel } from "./AutomationActionBuildScreen";
import { AutomationLibraryPanel, placeKey, type PlaceTarget } from "./AutomationLibraryPanel";
import { AutomationPicture } from "./AutomationPicture";
import {
  AutomationRoleCards,
  AutomationRoleHead,
  AutomationRoleList,
  AutomationRoleTable,
  AutomationRoleTriggers,
} from "./AutomationRoles";
import { automationGraph, pictureOrder } from "./automationLayout";
import { useAgents } from "./automationPanel";
import { AutomationActionMake } from "./AutomationActionMake";
import { AutomationActionOver } from "./AutomationActionOver";
import { AutomationHeldBy } from "./AutomationHeldBy";
import { UnsavedDot, useSaved } from "./AutomationSaved";
import { AutomationLooseTriggers, AutomationSettings, useHeldNumbers } from "./AutomationSettings";
import { AutomationStepPanel } from "./AutomationStepPanel";
import { AutomationTestPane, useAutomationTestRun } from "./AutomationTestPane";
import { AutomationTrigger } from "./AutomationTrigger";
import type { WhereTo } from "./automationParts";
import { useAutomationStart } from "../components/StartAutomation";
import {
  discardAutomation,
  exportAutomation,
  saveAutomation,
  startAutomationRoleAtTakeTask,
  useAutomation,
  useLaunchCheck,
} from "../core/automations";
import { confirmDialog, pickSaveAs } from "../core/dialog";
import { useBoundFolders } from "../core/boundFolders";
import { errSentence, errText, t, tf } from "../core/i18n";
import { builtinWord } from "../core/builtinWords";
import { Icon } from "../components/Icon";
import { Menu, MenuItem } from "../components/Menu";
import type { AutomationDetailDto, AutomationLaunchBlockDto } from "../bindings/bindings";

/** Where the library's pick will go: after which way out of which box — or, as a role's start, before
 *  any box, so the "here" stands alone. */
function whereTo(automation: AutomationDetailDto | null, target: PlaceTarget): WhereTo {
  if ("roleStart" in target) return null;
  if ("fromId" in target) {
    const from = automation?.placements.find((one) => one.id === target.fromId);
    const box = from === undefined ? "" : builtinWord(from.builtin, from.name);
    return { box, exit: target.exitName, builtin: from?.builtin };
  }
  const edge = automation?.edges.find((one) => one.id === target.edgeId);
  const from = automation?.placements.find((one) => one.id === edge?.fromId);
  const to = automation?.placements.find((one) => one.id === edge?.toId);
  const box = from === undefined ? "" : builtinWord(from.builtin, from.name);
  const next = to === undefined ? undefined : builtinWord(to.builtin, to.name);
  return { box, exit: edge?.exitName, builtin: from?.builtin, next };
}

/** The reasons whose gap is inside the action a box holds whatever step they name: an action with no
 *  step, one still being written, a way out of it handing on the task, and a required output of one of
 *  its ways out that no step inside hands anything to. */
const MENDED_IN_ACTION = new Set([
  "not_ready_automation_action_empty",
  "not_ready_automation_action_draft",
  "not_ready_automation_hands_on_task_taken",
  "not_ready_automation_unfilled_exit_output",
]);

/**
 * **Where a reason the automation cannot start for is mended** — on the automation's own picture, by
 * pressing its box, or inside the action the box holds, on the step core names (`inside_step`) if it
 * names one. A way out or an input inside the action reads the same as one of the box's own, and the
 * box's panel cannot mend it. A built-in's action is Amenbo's own and nobody edits inside it.
 */
function mendedIn(
  block: AutomationLaunchBlockDto,
  box: AutomationDetailDto["placements"][number],
): { action: number; step?: number } | null {
  if (box.builtin !== undefined) return null;
  const inside = block.fields.inside_step as string | undefined;
  if (inside !== undefined) return { action: box.actionId, step: Number(inside) };
  return MENDED_IN_ACTION.has(block.code) ? { action: box.actionId } : null;
}

/** What the panel is showing, if anything. */
type Showing =
  | { kind: "box"; id: number }
  | { kind: "library"; target: PlaceTarget }
  | { kind: "about" }
  | { kind: "test" };

/** The build screen's two tabs: one role at a time, or what is across the roles. */
type Tab = "role" | "all";
const TABS: { id: Tab; label: () => string }[] = [
  { id: "role", label: () => t("auto.build.roles") },
  { id: "all", label: () => t("auto.build.all") },
];

export function AutomationBuildScreen({
  id, projectId, workspaceOpen, openingBox, openingTrigger, onBack, onOpenAction, onGoToRun,
}: {
  id: number;
  /** Whose project this automation is — what the machine is asked about, and where its folders are. */
  projectId: number | null;
  /**
   * Whether the workspace is standing. It is handed down rather than asked here: which window holds
   * it is the shell's to know (`../shell/AppShell`, `AMB-D-753`), and core refuses a launch without
   * it — last of its three refusals, so a half-built automation is named before a window is.
   */
  workspaceOpen: boolean;
  /** The box to arrive with pressed — the one a run stopped at, sent here from its pane
   *  (`AMB-T-5539`). */
  openingBox?: number;
  /** The trigger whose card to arrive with open — one pressed on the "triggers" tab, which lists every
   *  project's (`./TriggersTab`). */
  openingTrigger?: number;
  onBack: () => void;
  /** Go to one library action's own build screen, full screen — the press over the one opened here. */
  onOpenAction: (actionId: number) => void;
  /** Go to the pane a run going on this automation is drawn in — or a launch's with no run yet, for a
   *  press on Start (`../components/StartAutomation`). */
  onGoToRun?: (project: number, run: number | null, launch?: number | null) => void;
}) {
  const automation = useAutomation(id);
  // Nothing until something is pressed — a definition opens on the picture, and a box picked for the
  // reader would be one they did not choose. The one exception is a box they chose elsewhere: the one
  // a run stopped at, pressed on its pane's band.
  const [showing, setShowing] = useState<Showing | null>(
    openingBox === undefined ? null : { kind: "box", id: openingBox },
  );
  // Where the dialog that makes an action on the spot is about to put it, while it is open.
  // The dialog's target, and the name the library's search box held when it was pressed.
  const [making, setMaking] = useState<{ target: PlaceTarget; name: string } | null>(null);
  // The action standing over the picture, while one does, and the step inside it to open pressed.
  const [over, setOver] = useState<number | null>(null);
  const [overStep, setOverStep] = useState<number | undefined>(undefined);
  const openOver = (actionId: number, step?: number) => {
    setOverStep(step);
    setOver(actionId);
  };
  // What core put on for the reader while this screen was open — the built-in that closes a filed
  // task, after the first action (`AMB-T-5797`), and the built-in that takes a task, put on as a
  // role's start (`AMB-D-1123`) — marked on the picture so it is not taken for the reader's own.
  const [forYou, setForYou] = useState<ReadonlySet<number>>(new Set());
  const putForYou = (placed: number[]) => {
    if (placed.length > 0) setForYou((was) => new Set([...was, ...placed]));
  };
  // The tab shown under the head: "Roles" until another is pressed.
  const [tab, setTab] = useState<Tab>("role");
  // The role picked on the left, which what is built in the middle is for. None picked is the first,
  // and one that is gone — taken off, or only on a draft that was discarded — falls back to it too.
  const [roleId, setRoleId] = useState<number | null>(null);
  const role = automation?.roles.find((one) => one.id === roleId) ?? automation?.roles[0];
  // The trigger whose card stands beside the roles: one written, by its id, or a new one, aimed at the
  // role it was added from. One taken away meanwhile closes its card. None is open on arrival but the
  // one pressed on the "triggers" tab.
  const [triggerOpen, setTriggerOpen] = useState<{ id: number } | { new: number | undefined } | null>(
    openingTrigger === undefined ? null : { id: openingTrigger },
  );
  const openTrigger =
    triggerOpen === null || "new" in triggerOpen
      ? undefined
      : automation?.triggers.find((one) => one.id === triggerOpen.id);
  const triggerShown = (triggerOpen !== null && "new" in triggerOpen) || openTrigger !== undefined;
  const pickRole = (id: number) => {
    setRoleId(id);
    setTriggerOpen(null);
    setTab("role");
  };
  // The picture in the middle is that role's round from its waiting tasks — where they come from, what
  // it files for other roles (`automationGraph`) — laid out again only when the definition, the role,
  // the agents or what core put on for the reader change. A step that chose its own agent names it on
  // the picture as the table of carriers does.
  const agents = useAgents(projectId);
  const roundGraph = useMemo(
    () => automationGraph(automation, role?.id, (id) => agents.find((one) => one.id === id)?.label ?? id, forYou),
    [automation, role?.id, agents, forYou],
  );
  // A role just added is picked once it is in the list: it goes after the roles already there, so it
  // is the last once the list is longer than it was at the press.
  const [addedAt, setAddedAt] = useState<number | null>(null);
  const roles = automation?.roles;
  useEffect(() => {
    if (addedAt === null || roles === undefined || roles.length <= addedAt) return;
    setRoleId(roles[roles.length - 1].id);
    setAddedAt(null);
  }, [addedAt, roles]);
  const folders = useBoundFolders(projectId);
  const check = useLaunchCheck(id, projectId, folders.live.map((one) => one.path));
  // The press itself is the one every entrance makes (`../components/StartAutomation`): this screen
  // is where an automation is built, not a third place for a launch to behave differently.
  const { start, refused, starting } = useAutomationStart(projectId, workspaceOpen, onGoToRun);
  const test = useAutomationTestRun(projectId, () => setShowing({ kind: "test" }));
  const testing = showing?.kind === "test" ? test.testing : null;

  const pressed =
    showing?.kind === "box"
      ? automation?.placements.find((one) => one.id === showing.id) ?? null
      : null;
  const close = () => setShowing(null);
  // A role started by a task that starts nowhere is given its start with one press (`AMB-D-1123`): it
  // takes from its own waiting tasks, so the built-in that takes a task is the only start there is to
  // pick. One started by a trigger has its start picked off the library instead (`AMB-D-1127`). What
  // core refused is kept with the role it was pressed for, and goes once another role is picked.
  const [startRefused, setStartRefused] = useState<{ role: number; text: string } | null>(null);
  const startRole = (roleId: number) => {
    setStartRefused(null);
    startAutomationRoleAtTakeTask(roleId).then(
      putForYou,
      (e: unknown) => setStartRefused({ role: roleId, text: errText(e) }),
    );
  };
  const saved = useSaved(
    automation === null ? null : { saved: automation.saved, unsaved: automation.unsaved, counted: true },
  );
  // The headcounts and the run limit stepped on either tab and not yet written (`AMB-D-1189`): "Save"
  // writes them first, "Discard changes" drops them, and a number typed out of range holds "Save" back.
  const held = useHeldNumbers(id, automation, saved.fromHere);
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
  // Whether the save went through, so "Save and start" starts only on one that did.
  const saveNow = async (): Promise<boolean> => {
    let done = false;
    await keep(async () => {
      await held.flush();
      await saveAutomation(id);
      done = true;
    });
    return done;
  };
  const save = () => void saveNow();
  const discard = async () => {
    const version = automation?.saved?.version;
    if (version === undefined) return;
    if (!(await confirmDialog(tf("auto.saved.discardConfirm", { version })))) return;
    held.drop();
    await keep(() => discardAutomation(id));
  };
  // What is written out is the newest saved version, whatever is being written on it now. The file is
  // named after the automation; a path separator in the name would put it in another folder.
  const exportOut = async () => {
    const dest = await pickSaveAs(`${(automation?.name ?? "").replace(/[\\/]/g, "_")}.json`);
    if (dest === null) return;
    await keep(() => exportAutomation(id, dest));
  };
  // Listed only while there is something to save: a definition with nothing unsaved has nothing the
  // reasons would hold back.
  const saveBlocks = automation?.unsaved === true ? automation.saveBlocks : [];
  const unsaved = automation?.unsaved === true || held.pending;
  // Which roles hold changes not saved, and whether some are on no role: core's, with the numbers
  // still held here added. One a role holds counts one, and those on no role one between them.
  const changedRoles: ReadonlySet<number> = new Set([
    ...(automation?.unsavedRoles ?? []),
    ...(automation?.roles ?? []).filter((one) => held.holding(`role:${one.id}`)).map((one) => one.id),
  ]);
  const changedWhole = automation?.unsavedWhole === true || held.holding("limit");
  const changes = changedRoles.size + (changedWhole ? 1 : 0);
  const canSave = unsaved && saveBlocks.length === 0 && !held.refused && !keeping;
  const canDiscard = automation?.saved !== undefined && unsaved && !keeping;
  // A test run saves the draft for itself (`AMB-D-1219`), so never having saved is the one reason
  // that holds the start down without holding the test down.
  const testable =
    check !== null &&
    (check.ready || check.blocks.every((block) => block.code === "not_ready_automation_never_saved"));
  const folderPaths = () => folders.live.map((one) => one.path);
  // "Start" with changes not saved asks which of the two is meant first (`AMB-D-1265`).
  const [asking, setAsking] = useState(false);
  const pressStart = () => {
    if (unsaved) setAsking(true);
    else void start(id, folderPaths());
  };
  const saveAndStart = async () => {
    setAsking(false);
    if (await saveNow()) await start(id, folderPaths());
  };
  // The "⋯" at the head's far end, holding "Export" and "Edit", while it is open.
  const [moreAt, setMoreAt] = useState<{ x: number; y: number } | null>(null);
  const more = useRef<HTMLButtonElement | null>(null);
  const launchBlocks =
    check === null || check.ready
      ? []
      : check.blocks.filter(
          (block) => !saveBlocks.some((one) => one.code === block.code && one.message_en === block.message_en),
        );

  // The box holding the action over the picture: the one pressed to open it, or the one just made to
  // hold it, which nobody has pressed yet. Back lands on it pressed, and the head over the action
  // names it by its number on the picture.
  const holding =
    over === null
      ? undefined
      : pressed?.actionId === over
        ? pressed
        : automation?.placements.find((one) => one.actionId === over);
  const holdingNo = useMemo(() => {
    const graph = automationGraph(automation);
    return holding === undefined || graph === null ? undefined : pictureOrder(graph).numberOf.get(holding.id);
  }, [automation, holding]);
  const backFromOver = () => {
    if (holding !== undefined) setShowing({ kind: "box", id: holding.id });
    setOver(null);
  };

  // One reason the automation cannot be saved or started.
  const reasonLine = (block: AutomationLaunchBlockDto, nth: number) => {
    // A reason about one box opens that box, the way pressing it on the picture does. The two about
    // the automation as a whole name no box, and stay a line to read.
    const box = automation?.placements.find((one) => String(one.id) === block.fields.placement);
    // One whose gap is inside the action opens that action over the picture instead, on the step it
    // names — the box's panel would only send the reader on again.
    const mend = box === undefined ? null : mendedIn(block, box);
    return (
      <li key={`${block.code}-${nth}`}>
        {box === undefined ? (
          errSentence(block)
        ) : mend !== null ? (
          <button
            type="button"
            className="autolaunch__go"
            data-see={t("auto.launch.fix")}
            title={t("auto.launch.fix")}
            onClick={() => {
              setShowing({ kind: "box", id: box.id });
              openOver(mend.action, mend.step);
            }}
          >
            {errSentence(block)}
          </button>
        ) : (
          <button
            type="button"
            className="autolaunch__go"
            data-see={t("auto.launch.see")}
            title={t("auto.launch.see")}
            onClick={() => setShowing({ kind: "box", id: box.id })}
          >
            {errSentence(block)}
          </button>
        )}
      </li>
    );
  };

  return (
    <>
    <div className="actbuild" {...saved.capture}>
      <div
        className={`actbuild__head actbuild__head--wraps actbuild__head--framed${unsaved ? " actbuild__head--unsaved" : ""}`}
      >
        <button type="button" className="btn" onClick={onBack}>
          <Icon name="chevronLeft" /> {t("auto.build.back")}
        </button>
        {automation !== null && (
          <span className="autoid">{tf("auto.id", { id: automation.id })}</span>
        )}
        <span className="actbuild__name">{automation?.name ?? ""}</span>
        {saved.head}
        {unsaved && <span className="actbuild__changes">{tf("auto.saved.changes", { n: changes })}</span>}
        <span className="actbuild__presses">
          <button
            type="button"
            className="btn"
            disabled={!canDiscard}
            onClick={() => void discard()}
          >
            {t("auto.saved.discard")}
          </button>
          <button
            type="button"
            className={canSave ? "btn actbuild__save" : "btn"}
            disabled={!canSave}
            onClick={save}
          >
            {t("auto.saved.save")}
          </button>
          <button
            type="button"
            className={testing !== null ? "btn btn--on" : "btn"}
            aria-pressed={testing !== null}
            disabled={!testable || test.walking || projectId === null}
            onClick={() => {
              setShowing(null);
              test.test(id, automation?.name ?? "", folderPaths());
            }}
          >
            {t("auto.test.run")}
          </button>
          {/* Held down until the check answers: a press offered before it would be a guess the list
              under it may then contradict. */}
          <button
            type="button"
            className="btn btn--primary"
            disabled={check?.ready !== true || starting || keeping || projectId === null}
            onClick={pressStart}
          >
            {t("auto.start")}
          </button>
          <button
            ref={more}
            type="button"
            // Marked while "Edit" has the panel open, as the press itself was before it went in here.
            className={showing?.kind === "about" ? "btn btn--on actbuild__more" : "btn actbuild__more"}
            title={t("auto.build.more")}
            aria-label={t("auto.build.more")}
            aria-haspopup="menu"
            aria-expanded={moreAt !== null}
            onClick={(e) => {
              if (moreAt !== null) {
                setMoreAt(null);
                return;
              }
              // Under the button's right end, not at the pointer: a press from the keyboard has none.
              const box = e.currentTarget.getBoundingClientRect();
              setMoreAt({ x: box.right, y: box.bottom + 6 });
            }}
          >
            <Icon name="more" />
          </button>
          {moreAt !== null && (
            <Menu at={moreAt} align="end" from={more} label={t("auto.build.more")} onClose={() => setMoreAt(null)}>
              <MenuItem
                off={automation?.saved === undefined || keeping}
                onClick={() => {
                  setMoreAt(null);
                  void exportOut();
                }}
              >
                {t("auto.saved.export")}
              </MenuItem>
              <MenuItem
                // It opens and does not toggle: a second press while the panel stands is somebody
                // meaning to be there, and the panel's own × is the way out of it.
                onClick={() => {
                  setMoreAt(null);
                  setShowing({ kind: "about" });
                }}
              >
                {t("auto.build.edit")}
              </MenuItem>
            </Menu>
          )}
        </span>
      </div>
      {test.handing}

      {(saveBlocks.length > 0 ||
        keepRefused !== null ||
        launchBlocks.length > 0 ||
        refused !== null ||
        test.refused !== null) && (
        <div className="autolaunch">
          {saveBlocks.length > 0 && (
            <>
              <div className="autolaunch__head">{t("auto.saved.blocked")}</div>
              <ul className="autolaunch__blocks">{saveBlocks.map(reasonLine)}</ul>
            </>
          )}
          {keepRefused !== null && <div className="autolaunch__refused">{keepRefused}</div>}
          {launchBlocks.length > 0 && (
            <ul className="autolaunch__blocks">
              {/* Each reason names itself, so the sentence comes from the same place the press's
                  refusal writes its own from (`core/i18n`'s `errSentence`) — this list and that one
                  are the same words, and holding them apart is what let them drift. */}
              {launchBlocks.map(reasonLine)}
            </ul>
          )}
          {refused !== null && <div className="autolaunch__refused">{refused}</div>}
          {test.refused !== null && <div className="autolaunch__refused">{test.refused}</div>}
        </div>
      )}

      {automation !== null && (
        <AutomationHeldBy
          runs={automation.heldBy}
          savedVersion={automation.saved?.version}
          onGoToRun={onGoToRun}
        />
      )}

      <div className="actbuild__tabs" role="tablist" aria-label={automation?.name ?? ""}>
        {TABS.map((one) => (
          <button
            key={one.id}
            type="button"
            role="tab"
            className="actbuild__tab"
            aria-selected={tab === one.id}
            onClick={() => setTab(one.id)}
          >
            {one.label()}
            {(one.id === "role" ? changedRoles.size > 0 : changedWhole) && <UnsavedDot />}
          </button>
        ))}
      </div>

      {tab === "role" ? (
        <div className="actbuild__frame" role="tabpanel">
          <div className="actbuild__body">
            {automation !== null && (
              <AutomationRoleList
                automation={automation}
                held={held}
                changed={changedRoles}
                pickedId={role?.id ?? null}
                onPick={pickRole}
                onAdded={setAddedAt}
              />
            )}
            <div className="actbuild__main">
              {automation !== null && triggerShown ? (
                <AutomationTrigger
                  // Another trigger opened is another card, with nothing typed for the last one; so is a
                  // new one added from another role.
                  key={openTrigger?.id ?? `new-${triggerOpen !== null && "new" in triggerOpen ? triggerOpen.new : ""}`}
                  automation={automation}
                  trigger={openTrigger}
                  roleId={triggerOpen !== null && "new" in triggerOpen ? triggerOpen.new : undefined}
                  onClose={() => setTriggerOpen(null)}
                />
              ) : (
                <>
                  {automation !== null && role !== undefined && (
                    <>
                      <AutomationRoleHead
                        key={role.id}
                        role={role}
                        onRemoved={() => setRoleId(null)}
                      />
                      <AutomationRoleCards
                        key={`cards-${role.id}`}
                        automation={automation}
                        role={role}
                        held={held}
                        graph={roundGraph}
                      />
                      <AutomationRoleTriggers
                        automation={automation}
                        role={role}
                        onOpen={(trigger) => setTriggerOpen({ id: trigger.id })}
                        onAdd={() => setTriggerOpen({ new: role.id })}
                      />
                    </>
                  )}
                  <div className="autocard autocard--picture">
                    <div className="actbuild__canvashead">
                      <span className="autocard__label">{t("auto.build.picture")}</span>
                    </div>
                    <div className="actbuild__canvas">
                      <AutomationPicture
                        graph={roundGraph}
                        selectedBoxId={testing !== null ? test.marked : pressed?.id}
                        onPickBox={(box) => setShowing({ kind: "box", id: box })}
                        onInsert={(edgeId) => setShowing({ kind: "library", target: { edgeId } })}
                        onOpenExit={({ boxId, exitName }) => setShowing({ kind: "library", target: { fromId: boxId, exitName } })}
                      />
                      {role !== undefined && role.entryPlacementId === undefined && role.startsBy === "task" && (
                        <button type="button" className="btn btn--primary" onClick={() => startRole(role.id)}>
                          {tf("auto.pic.roleStart", { name: t("auto.bi.takeTask.name") })}
                        </button>
                      )}
                      {role !== undefined && role.entryPlacementId === undefined && role.startsBy === "trigger" && (
                        <button
                          type="button"
                          className="btn btn--primary"
                          onClick={() => setShowing({ kind: "library", target: { roleStart: role.id } })}
                        >
                          {t("auto.pic.roleStartPlace")}
                        </button>
                      )}
                      {role !== undefined && startRefused?.role === role.id && (
                        <span className="actpanel__refused" role="alert">{startRefused.text}</span>
                      )}
                    </div>
                  </div>
                </>
              )}
            </div>
          </div>
        </div>
      ) : (
        automation !== null && (
          <div className="autoall" role="tabpanel">
            <div className="autoall__main">
              <AutomationRoleTable automation={automation} held={held} changed={changedRoles} onOpen={pickRole} />
              <AutomationLooseTriggers
                automation={automation}
                onOpen={(trigger) => {
                  setTriggerOpen({ id: trigger.id });
                  setTab("role");
                }}
              />
            </div>
            <AutomationSettings automation={automation} held={held} />
          </div>
        )
      )}

      {automation !== null && showing?.kind === "library" && (
        <Panel
          // A panel opened for another line or another box is another panel, and opens at its head.
          key={placeKey(showing.target)}
          place={t("auto.pic.place")}
          title=""
          onClose={close}
        >
          <AutomationLibraryPanel
            // A new line pressed is a new pick: what was typed and opened for one line is not
            // carried to another.
            key={placeKey(showing.target)}
            target={showing.target}
            projectId={projectId}
            where={whereTo(automation, showing.target)}
            onPlaced={(placed) => {
              putForYou(placed);
              close();
            }}
            onMake={(name) => setMaking({ target: showing.target, name })}
          />
        </Panel>
      )}

      {testing !== null && (
        <Panel
          place={t("auto.test.place")}
          title={t("auto.test.noAgent")}
          onClose={() => {
            close();
            test.close();
          }}
        >
          <AutomationTestPane testing={testing} onMove={test.move} />
        </Panel>
      )}

      {automation !== null && showing?.kind === "about" && (
        <Panel
          place={t("auto.build.edit")}
          title={<AutomationNameField automation={automation} />}
          onClose={close}
        >
          <AutomationAboutPanel automation={automation} onDeleted={onBack} />
        </Panel>
      )}

      {pressed !== null && (
        <Panel key={pressed.id} place={t("auto.build.step")} title={builtinWord(pressed.builtin, pressed.name)} onClose={close}>
          <AutomationStepPanel
            automation={automation}
            placementId={pressed.id}
            onRemoved={close}
            onOpenAction={(actionId) => openOver(actionId)}
            onPlaceNext={(exitName) =>
              setShowing({ kind: "library", target: { fromId: pressed.id, exitName } })
            }
          />
        </Panel>
      )}

      {making !== null && (
        <AutomationActionMake
          into={making.target}
          name={making.name}
          where={whereTo(automation, making.target)}
          projectId={projectId}
          onMade={(actionId, placed) => {
            putForYou(placed);
            close();
            openOver(actionId);
          }}
          onClose={() => setMaking(null)}
        />
      )}

      {asking && automation?.saved !== undefined && (
        <StartUnsaved
          version={automation.saved.version}
          held={held.refused}
          onSaveAndStart={() => void saveAndStart()}
          onStart={() => {
            setAsking(false);
            void start(id, folderPaths());
          }}
          onCancel={() => setAsking(false)}
        />
      )}

      {saved.marks}
    </div>
    {/* Beside the screen's root rather than in it: React carries an event up its own tree through a
        portal, and one in the action over the picture would be read as this screen's field saving. */}
    {over !== null && (
      <AutomationActionOver
        actionId={over}
        openingStep={overStep}
        automationName={automation?.name ?? ""}
        boxNo={holdingNo}
        onBack={backFromOver}
        onFull={() => onOpenAction(over)}
        onAbandoned={() => {
          // The placement went with the action, so there is no box left to land on pressed.
          close();
          setOver(null);
        }}
      />
    )}
    </>
  );
}

/**
 * **What "Start" asks while changes are not saved** (`AMB-D-1265`): save them and start, start on the
 * version saved last without them, or neither. "Save and start" is held down only while a number typed
 * is out of range, as "Save" is; a save core refuses starts nothing, and says why under the head.
 */
function StartUnsaved({
  version,
  held,
  onSaveAndStart,
  onStart,
  onCancel,
}: {
  version: number;
  /** Whether a number typed is out of range, which holds "Save" down. */
  held: boolean;
  onSaveAndStart: () => void;
  onStart: () => void;
  onCancel: () => void;
}) {
  return createPortal(
    <div
      className="modal__overlay modal__overlay--raised"
      onClick={(e) => {
        if (e.target === e.currentTarget) onCancel();
      }}
      onKeyDown={(e) => {
        if (e.key === "Escape") onCancel();
      }}
    >
      <div className="closeask__modal" role="dialog" aria-modal="true" aria-labelledby="startunsaved-title">
        <div className="closeask__title" id="startunsaved-title">{t("auto.launch.unsavedTitle")}</div>
        <div className="closeask__why">{tf("auto.launch.unsavedWhy", { version })}</div>
        <div className="buttonrow">
          <button type="button" className="btn btn--primary" autoFocus disabled={held} onClick={onSaveAndStart}>
            {t("auto.launch.saveAndStart")}
          </button>
          <button type="button" className="btn" onClick={onStart}>
            {t("auto.launch.startUnsaved")}
          </button>
          <button type="button" className="btn" onClick={onCancel}>
            {t("dialog.cancel")}
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}
