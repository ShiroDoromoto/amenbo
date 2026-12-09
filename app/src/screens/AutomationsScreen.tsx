// The automations — one screen with five tabs in it, standing at one entrance: the sidebar's
// (`AMB-D-992`). A project has no screen of its own; this one is narrowed to it by the pulldown over
// the tabs, which picks "every project" or one of them. A project's header opens it with that project
// already picked.
//
// **One screen, not four entrances.** What a reader does here moves between them: a definition they
// have just built is the one they want to watch run, and the action a step carries is edited in the
// library and takes effect in every automation using it. Four sidebar entries would make four places
// out of one subject, and each of them would have to carry the way back to the others.
//
// The tabs run from making to running, left to right: "automations" — this one — "actions", the
// library (`./AutomationActionsTab`), "triggers", what starts on its own (`./TriggersTab`), "running"
// (`./RunningTab`) and "history" (`./HistoryTab`).
//
// **The "triggers" tab carries how many triggers are on**, beside its name: what starts by itself
// does so out of sight, and the count is what says there is something to look at (`AMB-D-1275`).
// A row there opens its automation's build screen with that trigger's card open, as a move of its own
// on the shell's history, so ＜ lands back on the list.
//
// **Every tab is the pulldown's**: with a project picked, the runs on "running" and "history" are
// that project's and the library is what it reaches; with every project, they are every project's,
// each row naming its project.
//
// **What can be changed is read off each row's owner, not off what is picked** (`AMB-D-992`). An
// automation opens here into its own project's build screen whichever the pulldown says, and a new one
// asks which project it is for when none is picked. An action is changed wherever it is listed
// (`./AutomationActionsTab`).
//
// **A definition opens into the build screen.** It is not a pane beside the list: what is being
// looked at is one automation's whole picture, and a list kept beside it would take the width the
// picture needs (`./AutomationBuildScreen`).
//
// **A library action opens the same way**, into the screen its steps are drawn in
// (`./AutomationActionBuildScreen`). It is the same move one layer down (`AMB-D-949`), so the list
// it replaces is the "actions" tab's rather than the "automations" tab's. The automation build
// screen opens one as well — the action it has just made on the spot, to be built (`AMB-D-956`) —
// and "back" from there lands on that build screen again, which is still open underneath.
//
// **A built-in opens the same way, to be read** (`./AutomationBuiltinScreen`): it is Amenbo's own, so
// what stands in place of the list is its definition rather than a screen to build it in.
//
// **The tabs stay over a build screen** (`AMB-T-5419`), so another tab is one press away rather than
// "back" and then the tab. The tab lit is the one the open screen belongs to — "actions" over an
// action, "automations" over an automation — and a press on any tab, that one included, closes what is
// open and lands on that tab's list.
//
// **Where the screen is lives on the shell's history, not in the screen** (`AMB-D-993`): the project
// picked, the tab and what is open are each a place, so ＜/＞ walk through them and the sidebar never
// points somewhere the screen is not. The screen's own "back" walks the same trail
// (`../shell/AppShell`).
//
// **A row leads with the automation's ID**, the number the terminal names it by
// (`amenbo automation start <ID>`): a name can be changed, so the ID is what ties a row on this
// screen to a line typed there.
//
// **A row starts its automation**, and whether it can be started is said by that
// press alone: it cannot be pressed while something is in the way, and what is in the way is read off
// it on hover. It is the build screen's own launch check, so the list and the build screen cannot
// disagree (`AMB-T-5272`). A badge beside it would say the same thing a second time (`AMB-T-5523`).
//
// **Archived rows are folded at the end**, counted, so the list is the automations in use and the
// ones put away stay one press off rather than mixed in among them.
//
// **A new one is made from the list**, which is where this side of the app makes one at all. The
// press takes a name and nothing else, and lands in the build screen on what it just made — what an
// automation is for is the picture, and a form asking for its notes first would be asked before
// there is anything to write them about (`AutomationNew`). With none yet, that press is the whole
// list: a sentence saying the list is empty would stand beside the one move it leaves.
//
// **"Import" stands beside "new"**: it takes in a file written out by "Export", always as a new
// automation, matched against nothing already here (`AMB-D-1033`). It asks which project, the way
// "new" does, when none is picked.
import { useState } from "react";
import type { Nav } from "../shell/AppShell";
import { AutomationActionBuildScreen } from "./AutomationActionBuildScreen";
import { AutomationActionsTab, firstLine } from "./AutomationActionsTab";
import { AutomationBuiltinScreen } from "./AutomationBuiltinScreen";
import { AutomationBuildScreen } from "./AutomationBuildScreen";
import { HistoryTab } from "./HistoryTab";
import { SavedMark } from "./AutomationSaved";
import { RunningTab } from "./RunningTab";
import { TriggersTab } from "./TriggersTab";
import { useAutomationStart } from "../components/StartAutomation";
import {
  addAutomation,
  importAutomation,
  useAutomations,
  useEveryAutomation,
  useLaunchCheck,
  useTriggerList,
} from "../core/automations";
import { Icon } from "../components/Icon";
import { useBoundFolders } from "../core/boundFolders";
import { dataAdapter } from "../mock/adapter";
import { asTyped, isEnterSubmit } from "../core/keys";
import { pickFiles } from "../core/dialog";
import { errSentence, errText, t, tf } from "../core/i18n";
import type { AutomationCardDto, AutomationTriggerRowDto } from "../bindings/bindings";

/** Which of the five tabs the screen is on. */
export type AutoTab = "automations" | "actions" | "triggers" | "running" | "history";

/**
 * **Where the screen is** — the project picked, the tab and what is open on it — held on the shell's
 * place rather than in the screen (`AMB-D-993`), so ＜/＞ walk through it. `nth` and `placement` are an
 * arrival's from a run's pane; a move inside the screen leaves both off. `trigger` is the card an
 * automation opens on, pressed on the "triggers" tab.
 */
export type AutoPlace = Pick<
  Nav,
  "pick" | "tab" | "automation" | "automationIn" | "action" | "builtin" | "placement" | "trigger" | "nth"
>;

// Spelled out rather than built from the id, so the key gate can see every label a reader can be
// shown (`core/i18n/sourceKeys.test.ts`).
const TABS: readonly { id: AutoTab; label: () => string }[] = [
  { id: "automations", label: () => t("auto.tab.automations") },
  { id: "actions", label: () => t("auto.tab.actions") },
  { id: "triggers", label: () => t("auto.tab.triggers") },
  { id: "running", label: () => t("auto.tab.running") },
  { id: "history", label: () => t("auto.tab.history") },
];

export function AutomationsScreen({
  place,
  onGo,
  onBack,
  workspaceOpen,
  onGoToRun,
}: {
  /** Where the screen is. */
  place: AutoPlace;
  /** Move inside the screen — a new place, pushed onto the shell's history. */
  onGo: (next: AutoPlace) => void;
  /** The screen's own "back", from whatever is open. */
  onBack: () => void;
  /** Whether the workspace is standing — the build screen's to hand to the press (`./AutomationBuildScreen`). */
  workspaceOpen: boolean;
  /** Go to the pane a run is drawn in, for a press on a row of the "running" tab — or a launch's, run
   *  or none, for a press on Start (`../components/StartAutomation`). */
  onGoToRun?: (project: number, run: number | null, launch?: number | null) => void;
}) {
  // The project the pulldown is on, or `null` for every project.
  const projectId = place.pick ?? null;
  const tab: AutoTab = place.tab ?? "automations";
  // What is open: a built-in over an action over a definition, since each is opened from the one
  // under it. The build screen replaces the list rather than standing beside it, so this is where the
  // screen is and not a selection within it.
  const open: Opened | null =
    place.automation === undefined || place.automationIn === undefined
      ? null
      : { id: place.automation, projectId: place.automationIn };
  const openAction = place.action ?? null;
  const openBuiltin = place.builtin ?? null;

  // The tab the reader sees lit: the open screen's own while one is open, the chosen one otherwise.
  const lit: AutoTab =
    openAction !== null || openBuiltin !== null ? "actions" : open !== null ? "automations" : tab;

  // A tab closes what is open and lands on that tab's list, as "back" does.
  const choose = (next: AutoTab) => onGo({ pick: place.pick, tab: next });

  // Another project picked closes what is open and stays on the tab: what was open is one project's,
  // and the list it lands on is the one the pulldown now says.
  const narrow = (next: number | null) => onGo({ pick: next ?? undefined, tab: place.tab });

  const openAutomation = (opened: Opened) =>
    onGo({ pick: place.pick, tab: "automations", automation: opened.id, automationIn: opened.projectId });

  // An action opened from the library, or from the build screen of a definition — which stays open
  // under it, so the screen's "back" lands on it again.
  const openActionOf = (id: number) =>
    onGo({
      pick: place.pick,
      tab: open === null ? "actions" : place.tab,
      automation: open?.id,
      automationIn: open?.projectId,
      action: id,
    });

  const openBuiltinOf = (key: string) => onGo({ pick: place.pick, tab: "actions", builtin: key });

  // A trigger pressed on the "triggers" tab opens its automation's build screen with its card open.
  const openTriggerOf = (row: AutomationTriggerRowDto) =>
    onGo({
      pick: place.pick,
      tab: "triggers",
      automation: row.automationId,
      automationIn: row.projectId,
      trigger: row.trigger.id,
    });

  // Read on every tab, not only the "triggers" tab: its name carries how many are on.
  const triggers = useTriggerList(projectId);
  const triggersOn = triggers?.tally.on ?? 0;

  const head = (
    <>
      <ProjectPick value={projectId} onPick={narrow} />
      <div className="autotabs" role="tablist" aria-label={t("auto.title")}>
        {TABS.map((one) => (
          <button
            key={one.id}
            type="button"
            role="tab"
            aria-selected={lit === one.id}
            className={`autotabs__tab ${lit === one.id ? "autotabs__tab--on" : ""}`}
            onClick={() => choose(one.id)}
          >
            {one.label()}
            {one.id === "triggers" && triggersOn > 0 && <span className="autotabs__count">{triggersOn}</span>}
          </button>
        ))}
      </div>
    </>
  );

  if (openBuiltin !== null) {
    return (
      <div className="autoscreen autoscreen--build">
        {head}
        <AutomationBuiltinScreen builtinKey={openBuiltin} onBack={onBack} />
      </div>
    );
  }

  if (openAction !== null) {
    return (
      <div className="autoscreen autoscreen--build">
        {head}
        <AutomationActionBuildScreen
          key={openAction}
          id={openAction}
          onBack={onBack}
          onGoToRun={onGoToRun}
          onGoToAutomation={(project, automation) => openAutomation({ id: automation, projectId: project })}
        />
      </div>
    );
  }

  if (open !== null) {
    return (
      <div className="autoscreen autoscreen--build">
        {head}
        <AutomationBuildScreen
          // Built again for each arrival, which is what presses the box it names.
          key={`${open.id}:${place.nth ?? 0}:${place.trigger ?? ""}`}
          id={open.id}
          projectId={open.projectId}
          workspaceOpen={workspaceOpen}
          openingBox={place.placement}
          openingTrigger={place.trigger}
          onBack={onBack}
          onOpenAction={openActionOf}
          onGoToRun={onGoToRun}
        />
      </div>
    );
  }

  return (
    <div className="autoscreen">
      {head}

      {tab === "triggers" && <TriggersTab projectId={projectId} list={triggers} onOpen={openTriggerOf} />}

      {tab === "running" && <RunningTab projectId={projectId} onGoToRun={onGoToRun} />}

      {tab === "history" && <HistoryTab projectId={projectId} />}

      {tab === "actions" && (
        <AutomationActionsTab
          // A fresh list per project picked: a form half filled in for one is not the other's.
          key={projectId ?? "every"}
          projectId={projectId}
          onOpen={openActionOf}
          onOpenBuiltin={openBuiltinOf}
        />
      )}

      {tab === "automations" && projectId === null && (
        <EveryAutomationList workspaceOpen={workspaceOpen} onOpen={openAutomation} onGoToRun={onGoToRun} />
      )}

      {tab === "automations" && projectId !== null && (
        <ProjectAutomationList
          key={projectId}
          projectId={projectId}
          workspaceOpen={workspaceOpen}
          onOpen={openAutomation}
          onGoToRun={onGoToRun}
        />
      )}
    </div>
  );
}

/** An open definition, with the project it is in. */
type Opened = { id: number; projectId: number };

/**
 * **The pulldown the screen is narrowed by** — every project, or one of them, in the sidebar's order.
 * It stands over the tabs because every tab is narrowed by it.
 */
function ProjectPick({ value, onPick }: { value: number | null; onPick: (project: number | null) => void }) {
  return (
    <label className="autopick">
      <span className="autopick__label">{t("auto.pick.label")}</span>
      <select
        value={value === null ? "" : String(value)}
        onChange={(e) => onPick(e.target.value === "" ? null : Number(e.target.value))}
      >
        <option value="">{t("auto.pick.every")}</option>
        {dataAdapter.listProjects().map((p) => (
          <option key={p.id} value={String(p.id)}>{p.name}</option>
        ))}
      </select>
    </label>
  );
}

/** One project's definitions, and the press that makes one there. */
function ProjectAutomationList({
  projectId,
  workspaceOpen,
  onOpen,
  onGoToRun,
}: {
  projectId: number;
  workspaceOpen: boolean;
  onOpen: (opened: Opened) => void;
  onGoToRun?: (project: number, run: number | null, launch?: number | null) => void;
}) {
  const automations = useAutomations(projectId);
  return (
    <>
      <AutomationNew
        projectId={projectId}
        first={automations.length === 0}
        onMade={(id, project) => onOpen({ id, projectId: project })}
      />
      <AutomationRows
        cards={automations.map((card) => ({ card, projectId }))}
        workspaceOpen={workspaceOpen}
        onOpen={(row) => onOpen({ id: row.card.id, projectId })}
        onGoToRun={onGoToRun}
      />
    </>
  );
}

/** Every project's definitions, each with its project, and the press that makes one in any of them. */
function EveryAutomationList({
  workspaceOpen,
  onOpen,
  onGoToRun,
}: {
  workspaceOpen: boolean;
  onOpen: (opened: Opened) => void;
  onGoToRun?: (project: number, run: number | null, launch?: number | null) => void;
}) {
  const automations = useEveryAutomation();
  return (
    <>
      <AutomationNew
        projectId={null}
        first={automations.length === 0}
        onMade={(id, project) => onOpen({ id, projectId: project })}
      />
      <AutomationRows
        cards={automations.map((one) => ({ card: one.card, projectId: one.projectId, projectName: one.projectName }))}
        workspaceOpen={workspaceOpen}
        onOpen={(row) => onOpen({ id: row.card.id, projectId: row.projectId })}
        onGoToRun={onGoToRun}
      />
    </>
  );
}

/** One definition as a row: whose it is, and the name the list names that project by with every project picked. */
type Row = { card: AutomationCardDto; projectId: number; projectName?: string };

/**
 * The rows of either list — the ones in use, then the archived ones folded under a count.
 *
 * The fold is closed on arrival, and stays as it was left while the list is re-read underneath.
 */
function AutomationRows({
  cards,
  workspaceOpen,
  onOpen,
  onGoToRun,
}: {
  cards: readonly Row[];
  workspaceOpen: boolean;
  /** Open the row's automation. */
  onOpen: (row: Row) => void;
  onGoToRun?: (project: number, run: number | null, launch?: number | null) => void;
}) {
  const [unfolded, setUnfolded] = useState(false);
  if (cards.length === 0) return null;
  const live = cards.filter((row) => !row.card.archived);
  const archived = cards.filter((row) => row.card.archived);
  const line = (row: Row) => (
    <li key={row.card.id}>
      <AutomationLine
        row={row}
        workspaceOpen={workspaceOpen}
        onOpen={() => onOpen(row)}
        onGoToRun={onGoToRun}
      />
    </li>
  );
  return (
    <ul className="autolist">
      {live.map(line)}
      {archived.length > 0 && (
        <li>
          <button
            type="button"
            className="autolist__fold"
            aria-expanded={unfolded}
            onClick={() => setUnfolded(!unfolded)}
          >
            <Icon name={unfolded ? "chevronDown" : "chevronRight"} />
            {tf("auto.archivedFold", { count: archived.length })}
          </button>
        </li>
      )}
      {unfolded && archived.map(line)}
    </ul>
  );
}

/**
 * One definition on a list — the row opens it, and the start press stands beside it.
 *
 * The press is not inside the row because a press inside a press is not one: the row would swallow
 * "start" and open the automation instead (the "running" tab's rows stand the same way). Where the
 * launch is refused, core's sentence goes under the row it was pressed on, as the build screen puts it
 * under its own press (`../components/StartAutomation`).
 */
function AutomationLine({
  row,
  workspaceOpen,
  onOpen,
  onGoToRun,
}: {
  row: Row;
  workspaceOpen: boolean;
  onOpen: () => void;
  onGoToRun?: (project: number, run: number | null, launch?: number | null) => void;
}) {
  const { card, projectId, projectName } = row;
  const folders = useBoundFolders(projectId).live.map((one) => one.path);
  const check = useLaunchCheck(card.id, projectId, folders);
  const { start, refused, starting } = useAutomationStart(projectId, workspaceOpen, onGoToRun);
  // What is in the way, read off the press on hover — the build screen's own list, in its words.
  const blocked = check === null || check.ready ? undefined : check.blocks.map((block) => errSentence(block)).join("\n");
  return (
    <>
      <div className="autolist__line">
        <button
          type="button"
          className={projectName === undefined ? "autolist__row" : "autolist__row autolist__row--everywhere"}
          onClick={onOpen}
        >
          <span className="autolist__name">
            <span className="autoid">{tf("auto.id", { id: card.id })}</span>
            {card.name}
            <SavedMark saved={card.saved} unsaved={card.unsaved} />
            {firstLine(card.notes) !== "" && <span className="auto__note">{firstLine(card.notes)}</span>}
          </span>
          {projectName !== undefined && <span className="autolist__project">{projectName}</span>}
          <span className="autolist__meta">{tf("auto.stepCount", { count: card.placements })}</span>
        </button>
        {/* Held down until the check answers: a press offered before it would be a guess. */}
        <span className="autolist__start" title={blocked}>
          <button
            type="button"
            className="btn btn--primary"
            disabled={check?.ready !== true || starting}
            onClick={() => void start(card.id, folders)}
          >
            {t("auto.start")}
          </button>
        </span>
      </div>
      {refused !== null && <div className="autolist__refused">{refused}</div>}
    </>
  );
}

/**
 * **Make an automation from the list** — a name, and then the build screen it was made for.
 *
 * It is drawn above the list, and in place of the list while there is none: the press a reader with
 * no automations needs is the same one, drawn where there is nothing else to look at.
 *
 * The name is held here while it is being typed and the box closes on the press, so nothing is left
 * open behind the build screen that arrives. A blank name is refused by not making anything: core
 * refuses it too, and a message about it would be a sentence in place of a button that simply does
 * not fire.
 *
 * **With every project picked, it asks which project first** (`AMB-D-992`): an automation is its
 * project's, and the pulldown does not say which. The press stays down until one is picked.
 *
 * **"Import" stands beside it** and lands the same way, on what the file was taken in as. With a
 * project picked, the press goes straight to the file picker; with none, it asks which project first.
 * A file that is not taken in leaves its reason under the head.
 */
function AutomationNew({
  projectId,
  first,
  onMade,
}: {
  /** The project picked, which is where it is made — or `null`, and then the form asks. */
  projectId: number | null;
  /** Whether the list has none yet — then the press is drawn alone, in the middle of the tab. */
  first: boolean;
  /** Open the build screen on what was just made, in the project it was made in. */
  onMade: (id: number, project: number) => void;
}) {
  const [open, setOpen] = useState<"new" | "import" | null>(null);
  const [name, setName] = useState("");
  // Where it is made, where the pulldown does not say: nothing picked until the reader picks.
  const [into, setInto] = useState("");
  // The press is held down while the write is under way, so a second Enter does not make a second
  // automation out of one name.
  const [making, setMaking] = useState(false);
  const project = projectId ?? (into === "" ? null : Number(into));
  const [refused, setRefused] = useState<string | null>(null);

  const close = () => {
    setOpen(null);
    setName("");
    setInto("");
    setRefused(null);
  };

  async function make() {
    if (project === null || making || name.trim() === "") return;
    setMaking(true);
    try {
      const id = await addAutomation(project, name.trim());
      close();
      if (id !== null) onMade(id, project);
    } finally {
      setMaking(false);
    }
  }

  async function take(dest: number) {
    if (making) return;
    const [src] = await pickFiles({ name: "JSON", extensions: ["json"] });
    if (src === undefined) return;
    setMaking(true);
    setRefused(null);
    try {
      const id = await importAutomation(dest, src);
      close();
      if (id !== null) onMade(id, dest);
    } catch (e) {
      setRefused(errText(e));
    } finally {
      setMaking(false);
    }
  }

  // With a project picked the file picker opens at once; with none, the form asks which project.
  const importPress = (
    <button
      type="button"
      className="btn"
      disabled={making}
      onClick={() => (projectId === null ? setOpen("import") : void take(projectId))}
    >
      {t("auto.import")}
    </button>
  );
  const refusal = refused !== null && <div className="autolist__refused">{refused}</div>;

  if (open === null && first) {
    return (
      <>
        <div className="autolist__first">
          <button type="button" className="btn btn--primary" onClick={() => setOpen("new")}>
            <Icon name="plus" /> {t("auto.newFirst")}
          </button>
          {importPress}
        </div>
        {refusal}
      </>
    );
  }

  if (open === null) {
    return (
      <>
        <div className="autolist__head">
          <button type="button" className="btn" onClick={() => setOpen("new")}>
            <Icon name="plus" /> {t("auto.new")}
          </button>
          {importPress}
        </div>
        {refusal}
      </>
    );
  }

  if (open === "import") {
    return (
      <>
        <div className="autolist__head">
          <div className="autolist__new">
            <select aria-label={t("auto.import.which")} value={into} onChange={(e) => setInto(e.target.value)}>
              <option value="">{t("auto.import.which")}</option>
              {dataAdapter.listProjects().map((p) => (
                <option key={p.id} value={String(p.id)}>{p.name}</option>
              ))}
            </select>
            <button
              type="button"
              className="btn btn--primary"
              disabled={making || project === null}
              onClick={() => { if (project !== null) void take(project); }}
            >
              {t("auto.import.pick")}
            </button>
            <button type="button" className="btn" onClick={close}>
              {t("auto.new.cancel")}
            </button>
          </div>
        </div>
        {refusal}
      </>
    );
  }

  return (
    <div className="autolist__head">
      <div className="autolist__new">
        {projectId === null && (
          <select aria-label={t("auto.new.which")} value={into} onChange={(e) => setInto(e.target.value)}>
            <option value="">{t("auto.new.which")}</option>
            {dataAdapter.listProjects().map((p) => (
              <option key={p.id} value={String(p.id)}>{p.name}</option>
            ))}
          </select>
        )}
        <label className="autolist__newname">
          <span className="actlib__sec">{t("auto.new.name")}</span>
          <input
            {...asTyped}
            autoFocus
            value={name}
            onChange={(e) => setName(e.target.value)}
            onKeyDown={(e) => { if (isEnterSubmit(e)) void make(); }}
          />
        </label>
        <button
          type="button"
          className="btn btn--primary"
          disabled={making || name.trim() === "" || project === null}
          onClick={() => void make()}
        >
          {t("auto.new.make")}
        </button>
        <button
          type="button"
          className="btn"
          onClick={close}
        >
          {t("auto.new.cancel")}
        </button>
      </div>
    </div>
  );
}
