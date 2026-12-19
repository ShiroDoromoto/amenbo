import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { CSSProperties, PointerEvent as ReactPointerEvent } from "react";
import { EmptySlot } from "./EmptySlot";
import { FolderChoice } from "./FolderChoice";
import { TerminalPane } from "./TerminalPane";
import { FolderRail } from "./FolderRail";
import { RailTriggers } from "./RailTriggers";
import { RootPick } from "../files/RootPick";
import { PaneOrder } from "./PaneOrder";
import type { Plate as Row, Say } from "../talk/nameplate";
import { hueOf } from "../talk/moving";
import { ProjectTabs } from "./ProjectTabs";
import { TriggerChip } from "./TriggerChip";
import { TriggerHoldBanner } from "./TriggerHoldBanner";
import {
  frameNames, keepLayout, nameFrame, savedLayout, type FrameNames, type NamedBy,
} from "../talk/frames";
import {
  addPane, closedFrame, closedIn, EMPTY_LAYOUT, filledPages, focusOn, folding, goPage, goProject,
  gridAt, landingOn, laidOut, movedTo, movedWithin, needsNobody, openedFrame, openedIn,
  pageCount, paneIdOf, paneIn, paneOfLaunch, paneOfTerminal, panesOf, reordered, resized, restored,
  runFrameId, runsKept, seatedIn, seatedOn, slotsOf, stoodForLaunch, stoodForLaunches, stoodForRun,
  terminalOf, withoutRuns, writing, type Frame, type Layout, type SavedLayout, type Seat, type Size,
} from "../talk/layout";
import { onStep, standingSteps, type BuiltinRun, type StepOpened, type StepRun } from "../talk/automationStep";
import { axisOnPane, sideOnPane, sizeStretchedTo } from "./paneDrag";
import { draggedFar, elementUnder, type Point } from "../core/pointerDrag";
import {
  clampRailWidth, clampSideNarrow, clampSideWide, clampTabsWidth, getRailShown, getRailWidth,
  getSideNarrow, getSideShown, getSideTab, getSideWide, getTabsCompact, getTabsWidth, setRailShown,
  setRailWidth, setSideNarrow, setSideShown, setSideTab, setSideWide, setTabsCompact, setTabsWidth,
  getRailTab, setRailTab, TABS_COMPACT_WIDTH, type RailTab, type SideTab,
} from "../talk/columns";
import { FilesPanel, openKey, type OpenFile, type Typed } from "../files/FilesPanel";
import { FolderTree } from "../files/FolderTree";
import { GitAsk } from "../files/GitAsk";
import { GitPanel } from "../files/GitPanel";
import type { DiffPick } from "../files/GitDiff";
import { rootShown, sectionsOf } from "../files/sections";
import { fileUnderAny } from "../files/fileUnder";
import { composeStartsOpen } from "../core/composeStartsOpen";
import { RefNavProvider, useLedgerNav } from "../core/refNav";
import { VisibleProvider } from "../core/visible";
import { showRolesOf } from "./runFaces";
import { forgetDeskOrdersBut } from "./deskOrders";
import { isBlankSpaceClose } from "./outsideClose";
import { useHandDrag } from "../files/handDrag";
import { Icon } from "../components/Icon";
import { useBoundFolders } from "../core/boundFolders";
import { chooseFolderFor, chooseWorkFolder, fetchBoundFolders } from "../core/mutations";
import { dataAdapter } from "../mock/adapter";
import { invoke } from "../core/ipc";
import type { PtySessionDto } from "../bindings/bindings";
import { inTauri } from "../core/snapshot";
import { errText, t, tf } from "../core/i18n";
import { builtinWord } from "../core/builtinWords";
import { fetchLiveLaunches, fetchLiveRuns, fetchRunCards, useRunCards, useTriggerList } from "../core/automations";
import { TriggerSoonNotice } from "./TriggerSoonNotice";
import { useQuery } from "../core/query";
import { roomWaitState, roundOf, runSayOf, waitingState } from "../core/runWords";
import { focusTerminal, pasteIntoTerminal, quotedPaths } from "../talk/terminal";

/** How long the pane a path was handed to keeps its ring on. Long enough for an eye that was in the
 *  panel to reach the pane, and short enough that what is left on the screen afterwards is the
 *  ordinary mark of the pane being worked in. */
const LANDED_MS = 900;

/** How long the row of pages has to go without scrolling to be at rest on one. A swipe, its momentum
 *  and the snap at the end all report a scroll every frame, so a gap this long is the end of them. */
export const SCROLL_REST_MS = 120;

/**
 * Where a carried pane would land — the pane it is over, which side of it, and which way that pane's
 * neighbours run (`./paneDrag`).
 *
 * The axis is carried with the side rather than worked out again where the mark is drawn: it is the
 * same answer the side was settled by, and reading it twice is two places for one midline.
 */
type Landing = {
  readonly id: string;
  readonly side: "before" | "after";
  readonly axis: "across" | "down";
};

/**
 * What one project's reading column is holding: the files open in it, in the order they were opened,
 * and which of them is on top.
 *
 * **It is one answer per project, for the run.** A path is read against one project's folders, so
 * the files a project was left reading mean nothing beside the next project's tree — and moving
 * away is not closing them. The face holds one of these per project and draws the one whose project
 * is on the screen, so a reader who goes and comes back finds the tabs they left (`AMB-D-835`).
 * Nothing of it is written down: what is kept between runs is the widths and the wish, and whether
 * the files themselves come back after a restart is not answered here (`../talk/columns`).
 */
type Reading = {
  open: OpenFile[];
  showing: string | null;
  /** What each of them was left holding, by `openKey` (`Typed`). The column draws one file at a
   *  time, so the text a reader typed into the others is here and nowhere else. */
  typed: Record<string, Typed>;
};

/** What a project nobody has opened a file on is holding, and what the face draws while it is on no
 *  project at all. */
const NOTHING_OPEN: Reading = { open: [], showing: null, typed: {} };

/** The map without the entry of this key — the same map where it had none, so nothing redraws. */
function droppedFrom<T>(had: ReadonlyMap<string, T>, key: string): ReadonlyMap<string, T> {
  if (!had.has(key)) return had;
  const left = new Map(had);
  left.delete(key);
  return left;
}

/** The same record without the named keys — and the record itself where it holds none of them, so
 *  that letting go of what was never held draws nothing again. */
function without<T>(all: Record<string, T>, keys: string[]): Record<string, T> {
  if (!keys.some((key) => key in all)) return all;
  const left = { ...all };
  for (const key of keys) delete left[key];
  return left;
}

/**
 * **The arrangement the store kept, less the panes of runs that need nobody** (`AMB-T-5633`): a run
 * completed, canceled, or failed and acknowledged is left behind as the app comes up, and its pane
 * with it (`../talk/layout`'s `withoutRuns`).
 *
 * Where the runs cannot be read, every pane comes back: a pane left over is one close away, and a run
 * waiting to be seen that went missing from the screen is not something a reader would know to look
 * for.
 */
async function settledRunsLeftOut(saved: SavedLayout | null): Promise<SavedLayout | null> {
  if (saved === null) return null;
  const runs = runsKept(saved);
  const cards = runs.length === 0 ? [] : await fetchRunCards(runs).catch(() => []);
  return settledLaunchesSeated(withoutRuns(saved, new Set(cards.filter(needsNobody).map((card) => card.run))));
}

/**
 * **The launches' panes the store kept, each with the seat to draw in front, and a pane for every
 * launch still going** (`../talk/layout`'s `seatedOn`, `AMB-D-1154`). A launch's seat is the oldest of
 * its runs somebody still has something to do with — going, held, or a failure nobody has acknowledged
 * (`AMB-D-955`), which is what the "running" tab lists.
 *
 * A launch still going keeps its pane with no seat where it has none, waiting for a task to take or
 * paused, and where the runs cannot be read. One that has ended with no seat is left behind. Where the
 * launches cannot be read, no launch's pane is left behind.
 */
async function settledLaunchesSeated(saved: SavedLayout): Promise<SavedLayout> {
  const [runs, launches] = await Promise.all([
    fetchLiveRuns().catch(() => []),
    fetchLiveLaunches().then(
      (all) => new Map(all.map((one) => [one.launch, one.project])),
      () => null,
    ),
  ]);
  const seats = new Map<number, number>();
  for (const card of [...runs].sort((a, b) => a.run - b.run)) {
    if (card.launch !== undefined && !seats.has(card.launch)) seats.set(card.launch, card.run);
  }
  return seatedOn(saved, seats, launches);
}

/**
 * The workspace, drawn inside the board's window — the second face of the one window (`AMB-D-753`).
 *
 * **It is not an editor and it does not pick anybody's AI.** What it holds is where the work happens
 * and which project that is: projects, panes, pages, and the arrangement of them. Editing a file,
 * reading a diff, choosing a model, offering somewhere to type a prompt — none of it is here, and the
 * absence is the design rather than a gap: what an agent's own interface does well it does inside the
 * pane, weekly, and anything drawn out here would be a worse copy of it that has to be kept up
 * (`AMB-D-747`). What this face adds is the thing no agent can add for itself — several of them at
 * once, each answering for a folder, with a ledger on the other side of one switch.
 *
 * **The project is chosen first and the pane after it.** The tabs down the edge name the projects;
 * the one picked there owns the whole screen, and a pane opened on it works in one of *that
 * project's* folders (`./FolderChoice`). There is no way to point a pane anywhere else, which is what makes the division
 * a division rather than a label.
 *
 * **Except on a machine that has no project**, where the order is the other way round and has to be:
 * the way in is drawn all the same, and the folder chosen at it raises the project it belongs to
 * (`raiseFirstProject`, `AMB-T-4358`). A face that drew nothing until a project existed would be a
 * face nobody could raise one from, which is a first run standing in front of an empty page.
 *
 * It is put up once and then left alone. Switching back to the ledger hides it with CSS rather than
 * taking it down, which is the one thing this component exists to guarantee: unmounting would take
 * the emulator with it, and a terminal whose pane went away is an agent nobody can get back to. The
 * caller therefore keeps this rendered for as long as the window is the workspace's home, and hides
 * it by hiding its own container.
 *
 * What it holds is the arrangement — which panes there are, whose project each is, which page is up,
 * how many it shows (`../talk/layout`) — because that is the one thing no pane can know: a pane is a
 * drawing of a session, and the places the drawings go are the face's. A pane carried onto another
 * page is taken down and put up again there, and the terminal in it goes on running, which is the same
 * thing splitting a window out does.
 *
 * When the window *stops* being the workspace's home — the user splits it out, or a language change
 * rebuilds the interface — this does come down, and the sessions do not: the panes detach, and this
 * face takes them up again when it comes back (see the adoption below).
 *
 * **It is the same face in either window.** Splitting the workspace out puts this component up in a
 * window of its own (`../talk.tsx`) rather than one pane of it: the rail, the pages, the sizes and
 * the files beside them all go, because a face that arrived on the second display with only a pane
 * left would be a person carrying one terminal out rather than moving where they work
 * (`AMB-D-753`). `ownWindow` is the whole of the difference, and it comes to two things.
 *
 * What runs in a pane is not settled here either. The frame put up inside each slot asks the host
 * which agent that folder starts with, and draws the offer or the install notice where that has no
 * single answer (`../talk/agent.ts`) — which is also where a refusal to start one is shown, so
 * nothing here holds a failure of its own.
 *
 * `note` is what the shell has to say about this face that the pane cannot — a window that could not
 * be split out, which is the press of the button here having come to nothing.
 *
 * `openIn` is the ledger asking for a folder to be worked in — the first loop's one button
 * (`app/src/components/FirstLoop.tsx`). It is where to work and whose project that is, and not what
 * to do about it: whether a pane is made or an open one reached for is this face's own
 * (`../talk/layout`).
 *
 * **The tabs are the one column that stays.** They are drawn at the edge of everything else because a
 * project holds everything else, and they cannot be closed: a project is what every other column here
 * is about, so a way to close them would be a way to have no project (`./ProjectTabs`, `AMB-D-838`).
 * What folds is the width their names take, and that is kept.
 *
 * **Both columns beside the panes can be put away, and each carries the way back.** The rail's is on
 * the top row and the file face's is on the panel itself, opened again from the same row; either can
 * be dragged wider, as far as leaves the middle a pane's worth of room (`../talk/columns`). What is
 * remembered is the wish, the width and which face the reading column was on — all three being the
 * person's. The history is the one face that is not kept: the column says nothing about git until
 * somebody presses for it (`AMB-D-905`).
 *
 * Beside the page is the file face (`app/src/files/FilesPanel.tsx`), rooted at the project this face
 * is on — the one picked on the rail, not the one selected on the ledger. `projectId` is only where
 * the face **starts**: a person who came to the workspace from a project is looking at that project,
 * and after that the rail is what moves it.
 *
 * **Where the window names no project, the one the last run was left on answers** (`../talk/layout`).
 * A launch is nobody coming from anywhere — the ledger opens on a project of its own accord — so a
 * face that took that would put the reader on it rather than on the project they were working in
 * (`AMB-T-4517`).
 */
export function WorkspaceFace({
  onWindow,
  ownWindow,
  note,
  projectId,
  onOpenLedger,
  openIn,
}: {
  /** The one button that changes how many windows the app is: on the board it takes the workspace
   *  into a window of its own, and in that window it folds the app back. It is handed nothing,
   *  because there is nothing about the arrangement the other side has to be told — what is kept
   *  is what the window that comes up reads (`../talk/layout`). */
  onWindow: () => void;
  /**
   * Whether this face has a window to itself — the one the workspace was split out into, rather than
   * the board's (`AMB-D-753`).
   *
   * It says two things and no more. The button above reads "fold back" instead of "split out", and
   * the arrangement is come back to where the person left it: which pane they were working in is
   * kept with the shape, and this is the window that has nobody to have asked. Everything else on
   * the face is the same in both windows, which is the whole point of splitting one out.
   */
  ownWindow?: boolean;
  note: string | null;
  /** The project the face opens on, where the window has one to say — a reader who went to a project
   *  and came to the workspace from it. Nothing where there was no such move: the window the workspace
   *  was split out into has no ledger to have been on, and the board's launch lands on a project
   *  without anybody picking it. Then the arrangement answers. */
  projectId?: number | null;
  /** Go to the ledger, for a record clicked in a file or on an empty frame. Nothing in the window
   *  the workspace was split out into: the ledger is the other window there, and raising it is the
   *  host's (`crate::windows::show_ref`, `../core/refNav`). */
  onOpenLedger?: () => void;
  /**
   * A folder the ledger asked this face to work in, whose project it is, and a count of the asking —
   * the count being what makes pressing the button twice two asks rather than a state that has not
   * moved. The ask is the ledger's to hold, so this face cannot put it down once it has answered;
   * the path pressed in a pane is this face's own ask, and that one is put down (`show`).
   *
   * **The project is named, never absent.** A pane belongs to a project and cannot be moved to
   * another one afterwards, so an ask that did not say which project it is about is one this face
   * would have to guess at — and a guess here is a pane put under the wrong project for good
   * (`AMB-T-3708`).
   *
   * **`pane` is an ask about a place rather than a folder** — the pane a task or a decision was made
   * in (`AMB-D-897`). It carries no folder, because the record it came off holds none: the place is
   * gone to where it is on the screen, and opened again under that same id where it is not, at which
   * point it is asked where it works the way every new pane is (`./EmptySlot`).
   */
  openIn?: { project: number; dir?: string; pane?: string; run?: number; launch?: number; nth: number } | null;
}) {
  const rootRef = useRef<HTMLDivElement>(null);
  // The reading column itself, so a press can be told apart from one inside it (`isBlankSpaceClose`).
  const sideRef = useRef<HTMLDivElement>(null);
  // A task pressed in a pane — a run's failed round filed as one, a built-in's card — opens on the
  // ledger, which is put in front of this face first (`useLedgerNav`).
  const ledgerNav = useLedgerNav(onOpenLedger);
  // Nothing is open until somebody opens something: a pane is made by opening one (`../talk/layout`),
  // so the face comes up with the way in and no boxes.
  const [layout, setLayout] = useState<Layout>(EMPTY_LAYOUT);
  const [names, setNames] = useState<FrameNames>(new Map());
  // Whether the arrangement has been answered for. Nothing is drawn into the page before it has: a
  // pane put up first and replaced afterwards would start a terminal in a frame the answer was about
  // to take away. Outside Tauri there is no host to read one from, so there is nothing to wait for.
  const [settled, setSettled] = useState(!inTauri());
  // The file a path clicked in a pane asked for, with the folder that pane is in. It is put down as
  // soon as it has been answered, which is what makes one press one opening: the same file clicked
  // again is a fresh ask, and an ask that stayed standing would be answered a second time whenever
  // the folders it is read against changed (`AMB-T-4812`).
  const [show, setShow] = useState<{ target: string; cwd: string | null } | null>(null);
  const [width, setWidth] = useState(() => (typeof window === "undefined" ? 0 : window.innerWidth));
  // The columns beside the panes: whether each was asked for, and how wide the person has made it.
  // Both are kept between runs, for the project they were asked for in (`../talk/columns`). A column
  // asked for is a column drawn — there is always room for one, which is what its ceiling is for
  // (`AMB-D-816`). They start at what the device kept, and the widths at the defaults, because the
  // face has no project until it is told which one it is on; the read below is what brings that
  // project's own answers in. What the file face is drawn at is its narrow width — the wide one is
  // `AMB-T-4253`.
  const [railShown, setRailShownState] = useState(() => getRailShown(null));
  // Which half of the rail is up. It is held here rather than in the rail because the width the
  // column is drawn at is held here and the two halves are worth different widths — a row of git's
  // is a path and a mark and a count, and the whole of it has to fit (`../talk/columns`).
  const [railTab, setRailTabState] = useState<RailTab>(() => getRailTab(null));
  // Whether the history has been pressed for. The column across the panes shows nothing about git
  // until it has been (`AMB-D-905`), so this is what puts its tab in that column's row — and it is
  // not kept, because a run nobody asked on should not come up on it.
  const [historyOpen, setHistoryOpen] = useState(false);
  // One path the history is narrowed to, as the folder holding it spells it — nothing for the whole
  // of the folder's. It is asked for from a row's own menu, which is in the rail on the other side
  // of the panes, so the face holds it the way it holds which face is up (`../files/GitHistory`).
  const [historyOnly, setHistoryOnly] = useState<{ root: string; path: string } | null>(null);
  // Whether the patches of the rows picked out in the rail have been pressed for, and what is picked
  // at this moment. The press is what puts the tab in the column's row; the set is what the face
  // draws, and it goes on moving under the face while the reader presses other rows
  // (`../files/GitDiff`). Neither is kept, for the reason the history's press is not.
  const [diffOpen, setDiffOpen] = useState(false);
  /** Whether the folder-wide search has been opened. Like the two above, it is a face somebody
   *  pressed for rather than one the column holds (`../files/SearchPanel`). */
  const [searchOpen, setSearchOpen] = useState(false);
  /** Which line a file about to be opened should be taken to, and which file that is — put down
   *  again the moment the editor has been (`../files/FileEditor`). */
  const [goTo, setGoTo] = useState<{ key: string; line: number } | null>(null);
  const [diffPick, setDiffPick] = useState<DiffPick | null>(null);
  // The front the folder the window is on sits at inside its repository, said as git answers it.
  // Whichever half of the rail is up reads it, so one of the two always has it.
  const [gitPrefix, setGitPrefix] = useState("");
  // Whether the project tabs are drawn compact, and how wide they are while their names are drawn.
  // The column itself is never closed (`./ProjectTabs`); both of these are kept for the device rather
  // than per project the way the columns beside the panes are, because what the column draws is the
  // same list of projects whichever one is on the screen (`AMB-D-848`, `AMB-D-1233`,
  // `../talk/columns`).
  const [tabsCompact, setTabsCompactState] = useState(getTabsCompact);
  const [namedTabs, setNamedTabsState] = useState(getTabsWidth);
  const [sideShown, setSideShownState] = useState(() => getSideShown(null));
  const [railWidth, setRailWidthState] = useState(() => getRailWidth(null, getRailTab(null)));
  const [narrowWidth, setNarrowWidthState] = useState(() => getSideNarrow(null));
  const [wideWidth, setWideWidthState] = useState(() => getSideWide(null));
  // Which of the two widths the column is drawn at. It is not kept: a width is how much room this
  // project's reading wants, where the step is what the reader is doing this minute — opening a file
  // asks for the wide one, and the next thing they press puts it back (`AMB-D-835`).
  const [wide, setWideState] = useState(false);
  // What the column is actually drawn at, which is the one the face hands the stylesheet.
  const sideWidth = wide ? wideWidth : narrowWidth;
  // The same for the tabs: folded, what they stand at is the mark's own width, which is not dragged.
  const tabsW = tabsCompact ? TABS_COMPACT_WIDTH : namedTabs;
  // Which of the file face's two the panel shows. It is held here rather than there because the row
  // that switches between them is here: the panel is only on the screen while it is open, so a
  // switch living inside it could not be the one that opens it (`../files/FilesPanel`). What it
  // starts as is the project's own answer, kept between runs (`../talk/columns`).
  const [tab, setTabState] = useState<SideTab>(() => getSideTab(null));
  // What each project's reading column is holding, kept by project (`Reading`). They are held here
  // rather than in either column because both answer to them: the tree in the rail marks the row the
  // file on top was opened from, and the column on the other side of the panes draws it
  // (`AMB-D-835`).
  //
  // **A file opened is added, never swapped in.** Reading one thing while another stays open is what
  // a reader does: a reference followed is a second file to hold, not a first one to give up.
  const [byProject, setByProject] = useState<Record<number, Reading>>({});
  // The one on the screen, which is the project the rail is on.
  const { open, showing, typed } =
    (layout.project === null ? null : byProject[layout.project]) ?? NOTHING_OPEN;
  // The one on top: whichever is named, and the first one where nothing is — a column holding files
  // with none of them drawn would be a row of tabs over an empty page.
  const reading = open.find((one) => openKey(one) === showing) ?? open[0] ?? null;

  /**
   * Move what the project on the screen is reading, leaving every other project's alone.
   *
   * A face on no project has nothing to move: there is no project to keep the answer under, and a
   * file cannot have been opened from a tree that is not drawn.
   */
  const takeReading = useCallback((step: (was: Reading) => Reading) => {
    const project = layout.project;
    if (project === null) return;
    setByProject((was) => {
      const before = was[project] ?? NOTHING_OPEN;
      const after = step(before);
      return after === before ? was : { ...was, [project]: after };
    });
  }, [layout.project]);
  // The question about where the pane being opened works, while it is up. It is not a frame: a place
  // is made by opening one, and one nobody finished opening is a box that says nothing
  // (`../talk/layout`). `note` on it is a binding the host refused.
  const [asking, setAsking] = useState<{ note: string | null; agent: string | null } | null>(null);
  // A press on the empty frame that arrived before the read of this project's folders did. It is state
  // rather than a ref because carrying it out is what the read landing does, and an effect has to be
  // told there is one to carry out (`../core/boundFolders`).
  const [held, setHeld] = useState<{ project: number; agent: string | null } | null>(null);
  /**
   * Which of the project's folders this window is on, as its path — the window's one answer to
   * which repository it is (`AMB-D-905`).
   *
   * **It is the face's and not the tree's** because it has more than one reader: the tree below is
   * rooted in it, and the git doors the rail is growing act on it. Nothing until a reader has
   * picked one, and a path this project is not bound to once they change project — both of which
   * fall to the first folder that is there (`../files/sections`), so nothing here has to be put
   * back.
   */
  const [pickedRoot, setPickedRoot] = useState<string | null>(null);

  const projects = dataAdapter.listProjects();
  const bound = useBoundFolders(layout.project);
  // How many triggers each project has switched on, for its tab (`./ProjectTabs`, `AMB-D-1275`), and
  // their sum for the bar's chip (`./TriggerChip`). It is every project's, because a project nobody has
  // open is the one whose run would come as a surprise. Its hold on every project is what the chip, the
  // tabs' marks and the banner under the bar (`./TriggerHoldBanner`) say while it lasts.
  const triggerList = useTriggerList(null);
  const triggersOn = useMemo(
    () => new Map((triggerList?.projects ?? []).map((p) => [p.projectId, p.tally.on])),
    [triggerList],
  );

  // The frames a person has just asked for a terminal in. It is a ref rather than state because it is
  // read at the moment a pane is put up and never drawn: a frame that has had its terminal started is
  // off the list, so coming back to a pane whose program exited offers the way to open one again
  // instead of quietly starting a second shell.
  const startNow = useRef(new Set<string>());
  // What each of those panes is to be opened with — the agent chosen on the empty frame it was
  // pressed on (`./EmptySlot`). A ref rather than state for the same reason `startNow` is one: it
  // is read where the pane is built and never drawn, and it is this pane's alone, so nothing about
  // it belongs in the arrangement that is kept (`../talk/layout`).
  const startWith = useRef(new Map<string, string>());

  // The pane a path was just handed to, while it is saying so, and the clock that takes the word
  // back. Nothing is remembered afterwards: what this is about is one act, and a pane that kept a
  // mark of it would be saying something about a file the reader has long since sent.
  const [landed, setLanded] = useState<string | null>(null);
  /**
   * **The step each run is standing on**, by the name its terminal goes by (`runFrameId`) — the pane's
   * id for a run's pane, and the seat's on a launch's pane, which holds one for every seat it has and
   * draws the one in front (`../talk/layout`'s `terminalOf`) (`../talk/automationStep`).
   *
   * It is state and not a ref, unlike `startNow` and `startWith`: what is in it decides what the pane
   * draws — which terminal, opened on which text — so a step that arrived without a redraw would be a
   * pane still running the step before it.
   */
  const [steps, setSteps] = useState<ReadonlyMap<string, StepRun>>(new Map());
  /**
   * **The built-in each run is showing instead**, by the same name (`AMB-D-964`). A run is on one or
   * the other: a step arriving takes the card away, and a built-in arriving takes the step.
   */
  const [builtins, setBuiltins] = useState<ReadonlyMap<string, BuiltinRun>>(new Map());
  /**
   * **The runs the panes on this face are drawing**, read by id (`AMB-T-5506`). What a step arrives
   * with says which step and which task; whether the run is going, held or over is the run's, and it
   * moves while a step's pane stands — the run ends with its last step still up.
   */
  const paneRuns = useMemo(
    () => [...new Set(layout.frames.flatMap((frame) => frame.run === null ? [] : [frame.run]))].sort((a, b) => a - b),
    [layout.frames],
  );
  const runCards = useRunCards(paneRuns);
  const runCardOf = useMemo(() => new Map(runCards.map((one) => [one.run, one])), [runCards]);
  /**
   * What the row says under the name, on a run's pane, by the frame (`../talk/nameplate`). It is the
   * run the place is standing for and the step it is on — both Amenbo's own values, neither of them
   * the agent's word about itself (`AMB-D-858`).
   *
   * **Where no step has arrived, the row is said off the run** (`AMB-T-5635`): a pane the store kept
   * comes back with the app, and a run held or failed opens no terminal to say it by (`runSayOf`).
   *
   * It is worked out here rather than in the pane because the panes being put in order include ones
   * on pages not drawn (`./PaneOrder`), and a card there says what that pane's row would.
   */
  const sayOf = useCallback((frame: Frame): Say | null => {
    if (frame.run === null) return null;
    const step = steps.get(terminalOf(frame));
    const builtin = step === undefined ? builtins.get(terminalOf(frame)) : undefined;
    const on = step ?? builtin;
    if (on === undefined) return runSayOf(runCardOf.get(frame.run));
    return {
      run: frame.run,
      automation: on.automationName,
      // A built-in's name, and the action standing where it was opened from, are
      // drawn in the screen's language (`builtinWord`); an agent's step has no key.
      step: builtinWord(builtin?.key, on.name),
      // Which box of the picture the step was opened from, which the pane numbers
      // it by once the picture has been read (`./TerminalPane`).
      automationId: on.automation,
      placement: on.placement ?? null,
      box: null,
      // A script step comes by the built-ins' road, but it runs the project's own
      // program and is not one Amenbo carries out, so the row does not call it a built-in.
      builtin: builtin !== undefined && builtin.program === undefined,
      interactive: step?.interactive ?? false,
      // Who carries the step out, and with what: the step's agent and model as the run
      // copied them, or the script and the command it runs. A built-in has its chip.
      by: step !== undefined
        ? { kind: "agent", agent: step.agent, model: step.model ?? null }
        : builtin?.program !== undefined ? { kind: "script" } : null,
      // What the step's badge says. A clean-room step comes by the built-ins' road with its agent's
      // line for a program, and is still an agent's step: it is asked first.
      stepBy: step !== undefined || builtin?.cleanRoom === true
        ? "ai"
        : builtin?.program !== undefined ? "script" : "builtin",
      cleanRoom: builtin?.cleanRoom === true,
      command: builtin?.program === undefined
        ? null
        : [builtin.program, ...(builtin.args ?? [])].join(" "),
      startedAt: on.startedAt === undefined ? null : Date.parse(on.startedAt),
      // How long the step is expected to take, which a quiet terminal is measured against: an
      // agent's step and a script step have one, a built-in has no terminal to be quiet.
      ...(on.expectedMinutes === undefined ? {} : { expectedMinutes: on.expectedMinutes }),
      // Which spot of the picture this step was opened from, said by the action
      // standing there (`AMB-D-949`). Null where that spot has since been taken off.
      action: on.actionName === undefined ? null : builtinWord(builtin?.key, on.actionName),
      // A built-in waiting for the next task is on none: what it still carries is the task
      // the run closed before it, and a line naming that one would say the run was on it.
      task: builtin?.waiting ? null : on.task ?? null,
      // The round the step is in, and the role it is worked under, are the run's (`roundOf`).
      ...roundOf(runCardOf.get(frame.run)),
      // Whether the run is going, held or over, and where a failure failed
      // (`AMB-T-5506`). Null until it has been read. A run whose built-in is waiting
      // for a task, or for room before an action that takes one run at a time, is still
      // running, and the row says what it is doing: waiting.
      state: builtin?.waiting
        ? waitingState(runCardOf.get(frame.run))
        : roomWaitState(runCardOf.get(frame.run)),
    };
  }, [steps, builtins, runCardOf]);
  /**
   * **How long each run's step is expected to take**, in minutes, by the name its terminal goes by —
   * the same as `steps` — for the seats of a launch's pane that are out of sight, whose silences are
   * measured against their own step's time (`./RunPicture`). An agent's step and a script step have
   * one; a built-in has no terminal to be quiet.
   */
  const expected = useMemo(() => {
    const out = new Map<string, number>();
    for (const [id, one] of builtins) if (one.expectedMinutes != null) out.set(id, one.expectedMinutes);
    for (const [id, one] of steps) out.set(id, one.expectedMinutes);
    return out;
  }, [steps, builtins]);
  /**
   * The arrangement as it stands, read by what arrives from outside a render.
   *
   * A step of a run is told to the window as an event, and what hears it has to know what is already
   * standing in that pane — the terminal of the step before it, which has to be given up before
   * another is opened. A closure over `layout` would answer with the arrangement as it was when the
   * listener was made.
   */
  const standing = useRef(layout);
  standing.current = layout;
  // Whether the panes are being put in order (`./PaneOrder`). Nothing about the arrangement moves
  // while it is up: what the modal holds is a proposal until the reader presses for it.
  const [ordering, setOrdering] = useState(false);
  // How to read the row of each pane that is drawn (`../talk/plate`). A ref rather than state: the
  // row changes with every chunk a terminal prints, and a face redrawn on each of them would spend
  // the panes' frames on a value nothing on this face draws. The modal reads it as it opens.
  const rows = useRef(new Map<string, () => Row | null>());
  const paneRow = useCallback((frame: string, read: (() => Row | null) | null) => {
    if (read === null) rows.current.delete(frame);
    else rows.current.set(frame, read);
  }, []);
  const landedFor = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => () => {
    if (landedFor.current !== null) clearTimeout(landedFor.current);
  }, []);

  useEffect(() => {
    let alive = true;
    void frameNames().then((known) => { if (alive) setNames(known); }).catch(() => {});
    return () => { alive = false; };
  }, []);

  // Which project the face opens on. It is taken once: after that the rail is what moves it, and a
  // face that followed the ledger's selection would take a person off the panes they were watching
  // every time they looked something up.
  const opensOn = projectId ?? projects[0]?.id ?? null;
  // Whether the window named that project, or whether it is the first one for want of an answer.
  // Read at the first render, for the reason `opensOn` is taken once: where the ledger has gone since
  // is not where the reader came to the workspace from.
  const told = useRef(projectId ?? null);
  useEffect(() => {
    if (opensOn === null) return;
    setLayout((was) => (was.project === null ? { ...was, project: opensOn } : was));
  }, [opensOn]);

  // The arrangement, read once as the face comes up, and the terminals that are still running taken
  // up again. What comes back is places and folders and no sessions, so a pane that came with it is
  // an offer to open a terminal — the person presses for the ones they want, and a window that
  // started them all would be starting work nobody asked for.
  //
  // **It comes with places on both sides of a run** (`AMB-D-869`): the arrangement is what the two
  // windows share the face with, so the window this workspace is split out into gets the panes as they
  // stand — and the first window of a run gets the rows the store kept, which are the same places
  // with nothing running in them.
  //
  // **What is running is a different question, and it is answered here.** A session with no pane
  // drawing it is one the other window was drawing a moment ago — the face moving between the two
  // windows is what leaves them loose (`AMB-D-753`). It is put back in the pane it was opened in, by
  // that pane's id (`AMB-D-897`), and in a new pane on the project being shown where the arrangement
  // no longer has that pane: a terminal nobody can see is a terminal nobody can end.
  //
  // The folder is not what pairs them. Two panes may share one, and a pane whose program has ended
  // shares it too — a session put there would leave its own pane offering to open, and pressing it
  // would resume the same conversation twice. Only a session opened without a pane is put in a free
  // one by folder, oldest first, the order the host answers in (`crate::pty::pty_sessions`).
  const restoring = useRef(false);
  // Whether the face has come down. It is the only thing that stops the restore, and it is kept
  // apart from the effect's own cleanup because the two are not the same event: the cleanup also
  // runs whenever the project or the count of projects turns over, which is exactly what happens
  // while the read is out on a machine whose ledger answers after the host does. Cancelling on
  // that stranded a read that is deliberately made once — the answer came back to nobody, the face
  // was never settled, and the page draws nothing at all until it is (`AMB-T-4398`).
  const gone = useRef(false);
  useEffect(() => {
    gone.current = false;
    return () => { gone.current = true; };
  }, []);
  useEffect(() => {
    // Waiting on the project, where there is one to wait for: it answers for the panes an older
    // build kept without one (`../talk/layout`).
    if (restoring.current || (layout.project === null && projects.length > 0)) return;
    restoring.current = true;
    void Promise.all([
      savedLayout().then(settledRunsLeftOut).catch(() => null),
      inTauri()
        ? invoke<PtySessionDto[]>("pty_sessions").catch(() => [] as PtySessionDto[])
        : Promise.resolve([] as PtySessionDto[]),
    ])
      .then(([saved, running]) => {
        if (gone.current) return;
        setLayout((was) => {
          // The project is read off `was` rather than out of the effect's own closure. The read
          // starts before the ledger has said which projects there are — a machine whose snapshot
          // has not landed has none, which is the one state this effect does not wait on — and by
          // the time it answers, the face has been told which project it is on. A restore that
          // carried the older answer would put the face back to having no project, and the page
          // draws nothing at all while it has none, so the way in would be gone from a face that
          // had one a moment ago (`AMB-T-4398`).
          let next = saved === null ? was : restored(saved, was.project, composeStartsOpen());
          // The project the reader was looking at, for the face that was not told one — the window
          // the workspace was split out into, which has no ledger to have taken one from, and the
          // board on a launch, where the project it opens the ledger at is nobody's answer about the
          // workspace (`AMB-T-4517`). It answers only where nothing came back to say it: an
          // arrangement with panes in it names the project of every one of them, and this is the run
          // that has none.
          if (told.current === null && next.frames.length === 0 && saved?.project != null) {
            // Through `goProject` rather than by writing the project in, so the face comes up at the
            // split that project was left at: the answers came back with the arrangement, and a
            // window that set the project by hand would draw it at whichever project's shape the
            // restore had landed on (`../talk/layout`).
            next = goProject(next, saved.project);
          }
          // A step's terminal is left to the run's own pane, which is stood below from what the
          // host holds: handed to a free place here it would be an ordinary pane in whichever
          // project the face is on, running a step nobody could tell was one.
          for (const session of running) {
            if (session.run != null) continue;
            const place = session.frame == null
              ? next.frames.find((frame) => frame.session === null && frame.folder === session.folder)
              : next.frames.find((frame) => frame.id === session.frame);
            const frame = place ?? (next.project === null
              ? null
              : (() => {
                const made = openedFrame(next, next.project, session.folder, composeStartsOpen());
                next = made.layout;
                return made.frame;
              })());
            if (!frame) continue;
            next = openedIn(next, frame.id, session.session, session.folder, session.agent);
          }
          // And the pane that was being worked in when the arrangement was last written, which is
          // the pane the person split the workspace out of (`../talk/layout`). It carries the page
          // and the project with it, so the window comes up where they left rather than on the first
          // place of the first project. The board never reads it back: which pane is being worked in
          // *now* is its own state, and an older write must not move a reader's place.
          if (ownWindow && saved?.splitOut != null) next = focusOn(next, saved.splitOut);
          return next;
        });
      })
      .finally(() => { if (!gone.current) setSettled(true); });
  }, [layout.project, projects.length, ownWindow]);

  // And written down as it changes, for the other window to read. Only the shape goes, so a session
  // opening or closing is not a write — what is written is where the panes are, not what is in
  // them.
  const shape = JSON.stringify(laidOut(layout));
  useEffect(() => {
    // Before the restore has been answered for, what is here is the face's own opening arrangement:
    // writing that would overwrite the one being read with a blank one — which, in the window the
    // workspace was split out into, is the face it was split out of.
    if (!settled || !inTauri()) return;
    void keepLayout(JSON.parse(shape) as ReturnType<typeof laidOut>).catch(() => {});
  }, [settled, shape]);

  // How wide the face actually is, which is what the columns beside the panes are held down to as a
  // window narrows (`../talk/columns`). Nothing is measured against the panes themselves: how much
  // room a pane is left is the reader's own answer about its size (`AMB-D-816`).
  useEffect(() => {
    const root = rootRef.current;
    if (!root || typeof ResizeObserver === "undefined") return;
    const watch = new ResizeObserver(() => {
      // A hidden face measures zero, and zero is not a narrow window — it is the other face being up.
      if (root.clientWidth > 0) setWidth(root.clientWidth);
    });
    watch.observe(root);
    return () => watch.disconnect();
  }, []);

  const named = useCallback((frame: string, name: string, by: NamedBy, carried = false) => {
    // What comes back is the whole set rather than an acknowledgement: a naming can be refused, and
    // drawing what was asked for would show a name that is not the frame's (`../talk/frames`).
    //
    // The session goes with it because the provider running in the frame is told the same name
    // (`AMB-D-872`), and which one that is only the arrangement knows — read here the way the one
    // below reads it. **A carried name is the one exception**: it came over with the session, so the
    // provider already has it and is left alone (`./TerminalPane`).
    //
    // `frame` is the name the pane's terminal goes by, which on a launch's pane is the seat's and not
    // the pane's id (`../talk/layout`'s `terminalOf`).
    setLayout((was) => {
      const session = paneOfTerminal(was, frame)?.session ?? null;
      void nameFrame(frame, name, by, session, !carried).then(setNames).catch(() => {});
      return was;
    });
  }, []);

  /**
   * A path drawn in a pane was clicked, as it was drawn.
   *
   * It travels with the folder **that pane** is in, because that is what a relative one is read
   * against and the pane is the only thing that knows it. Whether it lands inside the folder the
   * file face is rooted at is the face's own question, and it is asked there (`../files/FilesPanel`).
   */
  const pathClicked = useCallback((frame: string, target: string) => {
    setLayout((was) => {
      const cwd = was.frames.find((one) => one.id === frame)?.folder ?? null;
      setShow({ target, cwd });
      return was;
    });
  }, []);

  /** What is running in one frame, or nothing — which is also the whole of whether that pane can be
   *  handed a path. */
  const sessionIn = useCallback((frame: string | null) =>
    layout.frames.find((one) => one.id === frame)?.session ?? null, [layout.frames]);

  /** Put paths in front of what is running in one session, each written the way a shell reads as one
   *  thing and a space between them (`AMB-D-801`). A write that cannot land is nothing to say: the
   *  terminal ended between the hand-over and this, and the pane already draws what one ends with. */
  const pasteInto = useCallback((session: string, wholes: string[]) => {
    if (wholes.length === 0) return;
    void pasteIntoTerminal(session, quotedPaths(wholes)).catch(() => {});
  }, []);

  /**
   * Say on the pane itself that a path arrived in it, for as long as `LANDED_MS`.
   *
   * The mark is the face's rather than the pane's because what it is about is the moment, not the
   * pane: it goes up on one act and comes down by the clock, and there is one of them at a time. A
   * second hand-over into the same pane while the ring is up puts the clock back rather than
   * flashing twice — what the reader would see of two rings 200ms apart is one ring.
   */
  const landOn = useCallback((frame: string) => {
    setLanded(frame);
    if (landedFor.current !== null) clearTimeout(landedFor.current);
    landedFor.current = setTimeout(() => {
      landedFor.current = null;
      setLanded(null);
    }, LANDED_MS);
  }, []);

  // What `builtinArrived` reads the cards already up from — a closure over the state would answer
  // with the cards as they were when the listener was made, as `standing` says of the arrangement.
  const builtinsNow = useRef(builtins);
  builtinsNow.current = builtins;
  /**
   * **Which pane each run's card is drawn as**, by the pane's id — the part of the key that tells one
   * step from the next. A step already written is its execution row's id; one told before it is
   * written (`builtin_about_to` in `crate::automation`) has no row yet, and is given one of its own
   * here, which the same step keeps once it is told again written.
   */
  const builtinPanes = useRef(new Map<string, string>());
  const aboutTo = useRef(0);
  /**
   * **The terminal each seat of a launch is running now**, by the seat's run, with the launch it is a
   * seat of (`../talk/layout`'s `Frame.launch`). A launch's pane holds the terminal of the seat in
   * front; the others' are kept here, for the press that puts another seat in front (`seatedIn`) to
   * swap in, with the folder and agent it was started with. Its session is null where the seat's
   * terminal has ended.
   */
  const seats = useRef(new Map<number, Seat & { launch: number }>());
  /**
   * **The task each seat of a launch was last told on**, by the seat's run — null where its step had
   * none, before one is taken. What `rolesOnNewRound` tells a round ended inside a run by.
   */
  const roundsOf = useRef(new Map<number, number | null>());

  /**
   * **A step's terminal goes on the pane its run is drawn in** — the run's own pane, or its launch's
   * (`stoodForLaunch`), which is stood where there is none yet. On a launch's pane it goes on the frame
   * only where the seat is the one in front; another seat's is kept for when it is put there
   * (`keepSeat`). `before` is the terminal the run's step before had, which comes off the same way.
   */
  const putOn = useCallback((
    was: Layout,
    run: number,
    launch: number | null,
    project: number,
    before: string | null,
    session: string | null,
    folder: string | null,
    agent: string | null,
  ): Layout => {
    if (launch === null) {
      const cleared = before === null ? was : closedIn(was, before);
      const stood = stoodForRun(cleared, project, run).layout;
      return session === null ? stood : openedIn(stood, runFrameId(run), session, folder, agent);
    }
    const stood = stoodForLaunch(was, project, launch, run);
    if (stood.frame.run !== run) return stood.layout;
    const cleared = before === null ? stood.layout : closedIn(stood.layout, before);
    return session === null ? cleared : openedIn(cleared, stood.frame.id, session, folder, agent);
  }, []);

  /** Keep the terminal a seat of a launch is running now, as it arrives — before the arrangement
   *  takes it, so a step told right after this one reads it as the one before (`sessionOfRun`). */
  const keepSeat = (run: number, launch: number | null, seat: Seat) => {
    if (launch !== null) seats.current.set(run, { launch, ...seat });
  };

  /** Put the seat `run` in front of the launch's pane `frame`, with the terminal it has now. */
  const seatFront = (was: Layout, frame: string, run: number): Layout =>
    seatedIn(was, frame, run, seats.current.get(run) ?? null);

  /** The terminal the run `run` has on the face now: its seat's, or the one on its own pane. */
  const sessionOfRun = (run: number, launch: number | null): string | null => (launch === null
    ? standing.current.frames.find((frame) => frame.id === runFrameId(run))?.session ?? null
    : seats.current.get(run)?.session ?? null);

  /**
   * **A new round of a launch turns its pane back to the roles, where the round in front is over** —
   * completed, failed or canceled. The pane keeps the seat it has in front (`stoodForLaunch`), and a
   * reader left on that seat's terminal would see nothing of the round that has started; the roles
   * show it. The new round's terminal is not put in front: that is the reader's to press. A round in
   * front still going or held is left as it is.
   *
   * The seat in front is read again from the store, not off the cards drawn: the round before ended a
   * moment ago, and the cards may not have heard yet.
   *
   * **A round can also end inside the run in front**, which then goes on to its next task: a role
   * that takes a task works one round per task, and its run stays running across them. There the
   * round is told over by the step leaving the task the run was on (`roundsOf`): the first step of
   * the next round, the one about to take a task or the one that has taken another. `task` is
   * undefined where the run was stopped instead, which tells no round.
   */
  const rolesOnNewRound = (run: number, launch: number, task: number | null | undefined) => {
    const was = roundsOf.current.get(run);
    if (task !== undefined) roundsOf.current.set(run, task);
    const front = paneOfLaunch(standing.current, launch)?.run ?? null;
    if (front === null) return;
    if (front === run) {
      if (task !== undefined && typeof was === "number" && was !== task) showRolesOf(run);
      return;
    }
    if (seats.current.has(run)) return;
    void fetchRunCards([front]).then((cards) => {
      const status = cards.find((one) => one.run === front)?.status;
      if (status === "completed" || status === "failed" || status === "canceled") showRolesOf(front);
    }).catch(() => {});
  };

  /**
   * **A built-in is being carried out on a run, or has been** (`AMB-D-964`): stand the run's pane if
   * it has none, take the step before it off, and let the pane show what Amenbo is doing in place of
   * a terminal.
   *
   * It is told twice — as it starts and as it is done — and the second is the same card written over,
   * not a new arrival: the ring goes up once, as the card first takes the place. **The next step is a
   * new pane**, on the same spot or not: what tells two steps apart is the execution row, and a step
   * told before its row was written keeps the pane it was drawn as once it is told again with it.
   * The host has already ended the terminal of the step before (`crate::pty::end_steps_of`); what
   * comes off here is the frame's hold on it.
   *
   * **A script step comes with the terminal its program runs on** (`AMB-D-1016`), and that goes on the
   * frame the way an agent's step's does, for the pane to take up read-only (`./TerminalPane`). It is
   * told again with the same terminal once the program has ended, which is already on the frame.
   */
  const builtinArrived = useCallback((
    run: number,
    launch: number | null,
    project: number,
    builtin: BuiltinRun,
    before: string | null,
    session: string | null,
  ) => {
    const id = runFrameId(run);
    const was = builtinsNow.current.get(id);
    const fresh = was === undefined;
    // The same step told again: once more with the same row (the built-in that waits, held and then
    // done), or told before its row was written — the one about to be carried out, or waiting for
    // something to turn up — and told now with it.
    const told = was !== undefined && (
      was.runStep !== undefined
        ? was.runStep === builtin.runStep
        : was.placement === builtin.placement && was.key === builtin.key && was.name === builtin.name
    );
    const pane = told
      ? builtinPanes.current.get(id) ?? `about:${++aboutTo.current}`
      : builtin.runStep !== undefined ? `${builtin.runStep}` : `about:${++aboutTo.current}`;
    builtinPanes.current.set(id, pane);
    // Read by the next one told before this render, as the same step told written may be.
    builtinsNow.current = new Map(builtinsNow.current).set(id, builtin);
    setSteps((had) => droppedFrom(had, id));
    setBuiltins((had) => new Map(had).set(id, builtin));
    if (session === null || before !== session) keepSeat(run, launch, { session, folder: null, agent: null });
    setLayout((was) => {
      if (session !== null && before === session) return was;
      return putOn(was, run, launch, project, before, session, null, null);
    });
    if (fresh) landOn(paneIdOf(run, launch));
    // `keepSeat` writes only a ref.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [landOn, putOn]);

  /**
   * **A step of a run is ready**: stand the run's pane if it has none, give up the terminal of the
   * step before it, and let the pane open one on this step (`../talk/automationStep`).
   *
   * **The pane is not made the pane being worked in, and the screen does not move to it**
   * (`stoodForRun`). A run opens its pane by itself, and may be a run in a project the reader is not
   * looking at; what says a pane has arrived is the ring, which is up for a moment and gone.
   *
   * **The step's terminal is already running** — the host started it, and ended the one of the step
   * before it, whether or not this pane is drawn (`crate::pty::open_step`). What is done here is the
   * frame's half: the old session comes off it and the new one goes on, so the pane takes the step's
   * terminal up whenever it is drawn, on this page or when the reader turns to it.
   *
   * **A run stopped for a missing input is nothing for this face to do.** There is no terminal to put
   * in the pane, and what is standing in it is the last step's own output — the whole of what a
   * reader has to go on. Ending that belongs to whatever stopped the run (`AMB-T-5247`), taking the
   * pane away belongs to the pane's own control (`./TerminalPane`), and saying so belongs to the screen
   * the run is read on. It rides this road at all because one answer carries both outcomes, and the
   * press that started the run is owed the other one (`crate::automation`).
   */
  const stepArrived = useCallback((one: StepOpened) => {
    const id = runFrameId(one.run);
    const launch = one.launch ?? null;
    const before = sessionOfRun(one.run, launch);
    if (launch !== null) {
      const told = one.step !== undefined || one.builtin !== undefined;
      rolesOnNewRound(one.run, launch, told ? (one.step?.task ?? one.builtin?.task)?.id ?? null : undefined);
    }
    if (one.builtin !== undefined) {
      builtinArrived(one.run, launch, one.project, one.builtin, before, one.session ?? null);
      return;
    }
    if (one.step === undefined) return;
    const step = one.step;
    // The card is gone before this render too, for a built-in told next not to be taken for it.
    builtinsNow.current = droppedFrom(builtinsNow.current, id);
    setBuiltins((had) => droppedFrom(had, id));
    setSteps((had) => new Map(had).set(id, step));
    // **The step standing already, told again** because it took its task (`AMB-T-5427`,
    // `crate::automation::retell_task`). Its terminal is the one on the frame, so nothing comes off
    // or goes on and no ring is drawn: what changed is the row above the pane, which reads the step.
    if (before === step.session) return;
    keepSeat(one.run, launch, { session: step.session, folder: step.folder ?? null, agent: step.agent });
    setLayout((was) => putOn(was, one.run, launch, one.project, before, step.session, step.folder ?? null, step.agent));
    landOn(paneIdOf(one.run, launch));
    // `sessionOfRun` and `rolesOnNewRound` read only refs.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [landOn, builtinArrived, putOn]);

  useEffect(() => onStep(stepArrived), [stepArrived]);

  // **And the steps told before this face was up**, once the arrangement has been put back. The
  // workspace is built the first time it is asked for, and a run started before then — from the
  // command line, say — has its step's terminal running with nobody told (`crate::automation`'s
  // `StepsStanding`). Read after the restore rather than beside it, because the restore puts the
  // saved arrangement in place of what is here and would take a run's pane stood before it away.
  useEffect(() => {
    if (!settled) return;
    void standingSteps().then((all) => {
      if (gone.current) return;
      for (const one of all) stepArrived(one);
    });
    // Once, as the face settles: every step after that arrives by the event.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [settled]);

  // **And a pane for every launch still going that has none** (`AMB-D-1154`), once the arrangement
  // has been put back, for the reason the steps above wait for it. A launch started outside this
  // window — at the command line, or by a trigger — tells this face nothing until a step of it opens,
  // and one waiting for a task to take opens no run (`AMB-D-1123`), so it would go on unseen. The
  // launches are read again whenever a launch or a run moves (`automationRuns`), which is what a launch
  // started anywhere writes. The pane is stood the way a run's is — at the end of its project's panes,
  // moving neither the page nor the focus (`stoodForLaunches`). A read that fails stands nothing.
  //
  // **A launch whose pane a person took away is not stood again** (`droppedLaunches`). Taking it away
  // stopped the launch, but a read sent before the stop can answer after the pane has gone, still
  // naming it.
  const droppedLaunches = useRef(new Set<number>());
  const liveLaunches = useQuery(["automationRuns", "liveLaunches"], fetchLiveLaunches).data;
  useEffect(() => {
    if (!settled || liveLaunches === undefined) return;
    const left = liveLaunches.filter((one) => !droppedLaunches.current.has(one.launch));
    setLayout((was) => stoodForLaunches(was, left));
  }, [settled, liveLaunches]);
  // **A launch no longer going has its desks' order forgotten** (`./deskOrders`): ended, or stopped as
  // its pane was taken away — whatever project the reader is looking at.
  useEffect(() => {
    if (liveLaunches !== undefined) forgetDeskOrdersBut(liveLaunches.map((one) => one.launch));
  }, [liveLaunches]);

  /**
   * Hand a file the panel is showing to the pane the reader is working in — the reverse of
   * `pathClicked`, and the same pair of doors read the other way round.
   *
   * **The pane is the one with the focus**, which is what "this pane" means anywhere else on this
   * face: the panel is one thing beside as many panes as the page holds, and a reader who has just
   * been typing in one has already said which. A face with nothing running in the focused pane
   * hands nothing down, and the row's menu then draws no item for it (`../files/FilesPanel`).
   *
   * The file is already inside a folder the project is bound to — it is a row of this panel — so
   * there is nothing to carry: what a pane's own drop has to do first (`./TerminalPane`) is done
   * here by the file being where it is. The paths are pasted and no newline is sent.
   *
   * **However many rows the reader picked out** (`AMB-T-4242`): the panel says which rows its door
   * was about, and five paths reach a shell the way five dropped files do — quoted one by one, a
   * space between them.
   *
   * The paths are quoted, the same way a pane's own drop quotes them (`./TerminalPane`,
   * `AMB-D-801`): this is the same handover read the other way round, and a shell splits a name with
   * a space in it whichever door the path came through.
   *
   * **The pane is brought up, and says the path arrived.** Turning a page moves what is drawn and
   * not which pane is worked in (`../talk/layout`), so the focused pane is often not on the screen —
   * and a path pasted into a pane nobody can see is a hand-over the reader has no way to read. So the
   * pane is shown (`focusOn` brings its page with it) and its ring goes up for a moment. The other
   * road needs neither: a row carried onto a pane was let go while the reader was looking at it.
   */
  const handOver = useMemo(() => {
    const frame = layout.focus;
    const session = sessionIn(frame);
    if (frame === null || session === null) return undefined;
    return (wholes: string[]) => {
      pasteInto(session, wholes);
      setLayout((was) => focusOn(was, frame));
      landOn(frame);
    };
  }, [layout.focus, sessionIn, pasteInto, landOn]);

  /**
   * The other way a row of the panel reaches a pane: carried there, and let go on the one it is
   * meant for (`../files/handDrag`).
   *
   * **What is handed over is the same thing the menu hands over** — the paths, quoted, unsent — and
   * what differs is only which pane says so: the pointer's rather than the focus's. Which is why the
   * two land in the same place afterwards as a drop from the desktop does (`./TerminalPane`): a
   * person who carried a path into a pane has said which pane they mean, so it becomes the one being
   * worked in and the keyboard follows the path into it.
   *
   * A pane whose program has ended takes nothing, and does not offer to: there is nothing there to
   * hand a path to.
   */
  const { overFrame, press: carry } = useHandDrag(
    (frame, wholes) => {
      const session = sessionIn(frame);
      if (session === null) return;
      pasteInto(session, wholes);
      setLayout((was) => focusOn(was, frame));
      focusTerminal(document.querySelector<HTMLElement>(`[data-hand="${frame}"]`));
    },
    (frame) => sessionIn(frame) !== null,
  );

  const opened = useCallback(
    (frame: string, session: string, folder: string | null, agent: string | null) => {
      startNow.current.delete(frame);
      setLayout((was) => openedIn(was, frame, session, folder, agent));
    },
    [],
  );

  /**
   * Make the pane, now that where it works has been answered.
   *
   * `agent` is what the empty frame was set to when it was pressed (`./EmptySlot`). It rides beside
   * the frame rather than on it: what a pane opens with is that pane's, so it is not part of the
   * arrangement the windows hand between themselves (`../talk/layout`), and the project's own answer
   * is kept where answers are kept (`../talk/agent`).
   */
  const openPane = useCallback((project: number, folder: string, agent: string | null) => {
    setAsking(null);
    setLayout((was) => {
      const made = openedFrame(was, project, folder, composeStartsOpen());
      startNow.current.add(made.frame.id);
      if (agent !== null) startWith.current.set(made.frame.id, agent);
      return made.layout;
    });
  }, []);

  /** This project's first folder: chosen from outside the list because there is no list yet, and
   *  bound to this project rather than to one named after it (`../core/mutations`). */
  const bindFirstFolder = useCallback((project: number, agent: string | null) => {
    void chooseFolderFor(project)
      .then((chosen) => {
        // Cancelling is not a refusal and not an answer: nothing was opened, and nothing is left on
        // the screen to say it was.
        if (chosen === null) setAsking(null);
        else openPane(project, chosen, agent);
      })
      // The refusal has to be put somewhere, and where the reader was is where they still are: with
      // a folder to choose for this project.
      .catch((e: unknown) => setAsking({ note: errText(e), agent }));
  }, [openPane]);

  /**
   * The first project of all, raised by the folder chosen for it — the way in on a machine that has
   * none (`../core/mutations`).
   *
   * **It is the same one press the empty frame always is**, and what differs is where the folder
   * lands: with no project to bind it to, the folder raises the project it belongs to, named after
   * itself. That is the whole of the first run, and it is the only place left that takes this road —
   * wherever there is a project the folder is chosen among *that* project's own (`bindFirstFolder`).
   *
   * The project is read back off the ledger rather than returned: the write is answered before the
   * choice resolves, so what is in front of the read is the store with the new project in it, and it
   * is the only one there — this road is not walked on a machine that has any.
   */
  const raiseFirstProject = useCallback((agent: string | null) => {
    void chooseWorkFolder()
      .then((chosen) => {
        // Cancelling is not a refusal and not an answer: nothing was raised, and nothing is left on
        // the screen to say it was.
        if (chosen === null) return setAsking(null);
        const raised = dataAdapter.listProjects()[0];
        // Every folder that gets this far leaves a project behind — one raised for it, or the one a
        // dangling marker was healed onto (`crate::commands::folder_open`, `AMB-T-4360`); a folder
        // that could leave none is a refusal, and comes back through the catch below. So the ledger
        // being empty here is the write and the read disagreeing, and the way in is left standing
        // rather than a pane being opened on a project nobody can name.
        if (raised === undefined) return setAsking(null);
        openPane(raised.id, chosen, agent);
      })
      // The refusal has to be put somewhere, and where the reader was is where they still are: with
      // a folder to choose.
      .catch((e: unknown) => setAsking({ note: errText(e), agent }));
  }, [openPane]);

  /**
   * Where a press lands, now that what the project is bound to is known.
   *
   * Where the project is bound to one folder there is nothing to ask and the pane opens there — the
   * whole difference between the second pane in a project and the first is that the first had a
   * folder to settle. Where it is bound to several, or to none, the question goes up and no frame is
   * made until it is answered (`./FolderChoice`).
   */
  const openOrAsk = useCallback((project: number, agent: string | null) => {
    if (bound.live.length === 1) openPane(project, bound.live[0]!.path, agent);
    // A project bound to nothing has no list to choose from, so the press goes straight to the
    // picker: what is being answered is where this project *is*, and it is one press either way.
    else if (bound.live.length === 0) bindFirstFolder(project, agent);
    else setAsking({ note: null, agent });
  }, [bound.live, openPane, bindFirstFolder]);

  /**
   * Somebody asked for another pane in this project.
   *
   * **A read that has not come back is not an answer of none.** The folders are read again every time
   * the face lands on a project, and `live` is empty for as long as that read is out — so a press
   * answered from it puts the folder picker up on a project that is already bound, which reads as a
   * binding that has come undone (`AMB-T-3700`). The press is held instead and carried out below, so
   * that it is still one press and still opens where the project actually is.
   */
  const askToOpen = useCallback((project: number | null, agent: string | null) => {
    // Nothing is read for a machine with no project: there are no folders to be bound to one, so the
    // press goes straight to the picker and what it chooses raises the project (`raiseFirstProject`).
    if (project === null) return raiseFirstProject(agent);
    if (bound.answered) openOrAsk(project, agent);
    else setHeld({ project, agent });
  }, [bound.answered, openOrAsk, raiseFirstProject]);

  // The held press, once the read has come back. A press held while the face was on another project is
  // dropped rather than carried over: it was pressed on that project's frame, and opening a pane in a
  // project nobody is looking at is not what was asked for.
  useEffect(() => {
    if (held === null) return;
    if (held.project !== layout.project) { setHeld(null); return; }
    if (!bound.answered) return;
    setHeld(null);
    openOrAsk(held.project, held.agent);
  }, [held, bound.answered, layout.project, openOrAsk]);

  /**
   * Somebody asked for another pane, from the strip beside the panes.
   *
   * **It does not open one.** What it does is go to where one would go — the page with a gap in it, or
   * a page brought into being where every one of them is full — and the empty frame there is what the
   * next press lands on (`../talk/layout`). The asking and the opening are two presses because the
   * empty frame is where what to open with is chosen, and a press that skipped it would be choosing
   * for the person.
   */
  const askForRoom = useCallback(() => {
    setAsking(null);
    setLayout(addPane);
  }, []);

  // A folder the ledger handed in, and the project it named. Nothing is done with it before the
  // restore has been answered for: the panes that come back are what an already-open one is found
  // among, and seeding one first would put a terminal in a frame the restore was about to take away.
  //
  // **The pair is checked before a pane is made, and nothing here fills a gap in it.** A pane belongs
  // to a project and can never be moved to another, so a folder opened under a project it is not
  // bound to is a mistake nobody can undo from the screen — the pane has to be closed and opened
  // again. Falling back on the project the face happened to be showing is what put one there: the
  // ask carried a folder from a project nobody was looking at (`AMB-T-3708`).
  //
  // A read that does not come back is not a pairing either. Nothing opens on it, for the same reason
  // nothing is drawn from an unanswered one (`../core/boundFolders`).
  //
  // The press is honoured once. `nth` is what says a second press is a second answer, so pressing the
  // button again on a folder already open goes to that pane rather than opening a second terminal in
  // it.
  useEffect(() => {
    if (!settled || !openIn) return;
    const { project, dir, pane, run, launch } = openIn;
    // An ask that names a pane is answered here and goes no further: what it is about is a place, and
    // whether that place is on the screen is this layout's answer alone — no folder to check against
    // the project's bindings, because the record it came off holds none (`AMB-D-897`).
    if (pane) {
      setLayout((was) => {
        // **A launch's place is gone to with the seat asked for in front** (`../talk/layout`'s
        // `Frame.launch`): the launch has one pane, and the run pressed for is a seat of it. Where
        // nothing stands for the launch yet, it is stood with that seat in front.
        //
        // **A launch asked for with no run is stood with no seat in front** — Start, on an
        // automation waiting for a task to take (`../components/StartAutomation`). Its roles are
        // what the pane shows until the first seat arrives and is put in front (`stoodForLaunch`).
        if (launch !== undefined && run === undefined) {
          const stood = stoodForLaunch(was, project, launch, null);
          return focusOn(stood.layout, stood.frame.id);
        }
        if (launch !== undefined && run !== undefined) {
          const there = paneOfLaunch(was, launch);
          if (there) return focusOn(seatFront(was, there.id, run), there.id);
          const stood = stoodForLaunch(was, project, launch, run);
          const seat = seats.current.get(run);
          return focusOn(
            seat?.session == null
              ? stood.layout
              : openedIn(stood.layout, stood.frame.id, seat.session, seat.folder, seat.agent),
            stood.frame.id,
          );
        }
        if (was.frames.some((one) => one.id === pane)) return focusOn(was, pane);
        // **A run's place is stood for the run.** The id would be the same either way, and the frame
        // would not: a place stood as an ordinary empty pane knows nothing about the run, so the step
        // that opens next would look for the run's pane, find none, and stand a second one under this
        // very id (`../talk/layout`). This is the road a row of the "running" tab travels, where the
        // run it is about has not taken a lane yet and so has no pane.
        if (run !== undefined) {
          const stood = stoodForRun(was, project, run);
          return focusOn(stood.layout, stood.frame.id);
        }
        // Opened again under the same id, which is what keeps a provider pointed at a home of its own
        // pointed at the same one (`crate::pane_home`). It is not started: the record names neither
        // the folder nor the provider, and both are asked for on the empty frame the way they are for
        // any pane (`./EmptySlot`).
        return openedFrame(was, project, null, composeStartsOpen(), pane).layout;
      });
      return;
    }
    if (dir === undefined) return;
    let alive = true;
    void fetchBoundFolders(project)
      .then((folders) => {
        if (!alive || !folders.some((one) => one.path === dir)) return;
        setLayout((was) => {
          const open = paneIn(was, project, dir);
          if (open) return focusOn(was, open.id);
          const made = openedFrame(was, project, dir, composeStartsOpen());
          // The same mark a press on the empty frame leaves (`openPane`): this frame is one a person
          // pressed for, so the pane opens rather than offering to.
          startNow.current.add(made.frame.id);
          return made.layout;
        });
      })
      .catch(() => {});
    return () => { alive = false; };
    // `nth` is what makes the same folder asked for twice two answers.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [openIn?.nth, settled]);

  /**
   * **The key that looks through the whole folder** (`AMB-D-910`). It is heard on the window rather
   * than on any one column, because what it opens is a face of the column across the panes and a
   * reader presses it from wherever they are — the rail, a pane, a file they are reading.
   *
   * It opens the column too. A key that put a face up behind a closed column would be a key that
   * did nothing, on the one face nothing else opens.
   */
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (e.key.toLowerCase() !== "f" || !(e.metaKey || e.ctrlKey) || !e.shiftKey || e.altKey) return;
      e.preventDefault();
      setSearchOpen(true);
      setSideShownState(setSideShown(layout.project, true));
      setTabState(setSideTab(layout.project, "search"));
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [layout.project]);

  /** Ask for a half. The answer is kept for the project: which of the two a person is on is theirs,
   *  not the run's. */
  const takeTab = useCallback((which: SideTab) => {
    setTabState(setSideTab(layout.project, which));
  }, [layout.project]);

  /** Ask for a side, or put it away. The wish is kept either way — a person who closed the rail in a
   *  project has closed it there, and it stays closed across runs until they ask for it again. */
  const wantRail = useCallback((want: boolean) => {
    setRailShownState(setRailShown(layout.project, want));
  }, [layout.project]);

  const wantSide = useCallback((want: boolean) => {
    setSideShownState(setSideShown(layout.project, want));
    // The column closing takes both git faces' tabs out of the row with it. Each is a face somebody
    // pressed for rather than one the column holds, so closing the column is where the press is
    // spent (`AMB-D-905`, `../files/GitHistory`, `../files/GitDiff`).
    if (!want) {
      setHistoryOpen(false);
      setDiffOpen(false);
      setSearchOpen(false);
    }
  }, [layout.project]);

  /**
   * Open the history of the folder the window is on, in the column across the panes.
   *
   * **Three things at once, because they are one answer**: the column is what draws it, the wide
   * width is the room a patch is read in, and the tab is what a reader goes back to it by. It is
   * the same three a file opened from the tree asks for (`openFile`).
   */
  const openHistory = useCallback((only: { root: string; path: string } | null = null) => {
    setHistoryOnly(only);
    setHistoryOpen(true);
    takeTab("history");
    wantSide(true);
    setWideState(true);
  }, [takeTab, wantSide]);

  /**
   * Read what the rows picked out in the rail are holding, in the column across the panes.
   *
   * The same three things the history asks for, and for the same reasons: the column draws it, the
   * wide width is the room a patch is read in, and the tab is what a reader goes back to it by.
   */
  const openDiff = useCallback(() => {
    setDiffOpen(true);
    takeTab("diff");
    wantSide(true);
    setWideState(true);
  }, [takeTab, wantSide]);

  /** Fold the project names away, or bring them back. Kept the same way the wishes above are. */
  const wantCompact = useCallback((want: boolean) => {
    setTabsCompactState(setTabsCompact(want));
  }, []);

  /** Go to a project. It is the one move two places on this face make — the tabs at the edge and the
   *  rail's list of projects — and what it does is the same from either: the question about where a
   *  pane works goes with the project it was asked about (`./EmptySlot`). */
  const takeProject = useCallback((project: number) => {
    setAsking(null);
    setLayout((was) => goProject(was, project));
  }, []);

  // Dragging the edge between a column and the panes. The width follows the pointer while it moves
  // and is kept when it stops, the way the board's own columns are dragged (`../shell/AppShell`).
  const dragging = useCallback(
    (measure: (at: number) => number, take: (px: number) => void, keep: (px: number) => number) =>
      (e: ReactPointerEvent) => {
        e.preventDefault();
        const onMove = (ev: PointerEvent) => take(measure(ev.clientX));
        const onUp = (ev: PointerEvent) => {
          document.removeEventListener("pointermove", onMove);
          document.removeEventListener("pointerup", onUp);
          document.body.style.cursor = "";
          document.body.style.userSelect = "";
          take(keep(measure(ev.clientX)));
        };
        document.body.style.cursor = "col-resize";
        document.body.style.userSelect = "none";
        document.addEventListener("pointermove", onMove);
        document.addEventListener("pointerup", onUp);
      },
    [],
  );

  // The tab column's edge. It stands at the face's own left, so its width is simply how far the
  // pointer has come from there — there is nothing to its left to take off the sum.
  const dragTabs = useMemo(
    () => dragging(
      (at) => clampTabsWidth(
        at - (rootRef.current?.getBoundingClientRect().left ?? 0),
        railShown ? railWidth : 0,
        sideShown ? narrowWidth : 0,
      ),
      setNamedTabsState,
      (px) => setTabsWidth(px, railShown ? railWidth : 0, sideShown ? narrowWidth : 0),
    ),
    // A column that is closed is taking nothing, so the tabs may have what it left (`../talk/columns`).
    [dragging, railShown, railWidth, sideShown, narrowWidth],
  );

  const dragRail = useMemo(
    () => dragging(
      // The rail's edge is its right one, and what is to its left is the tab column: the width is
      // how far the pointer is from the face's left, less what the tabs are taking.
      (at) => clampRailWidth(
        at - (rootRef.current?.getBoundingClientRect().left ?? 0) - tabsW,
        sideShown ? narrowWidth : 0,
      ),
      setRailWidthState,
      (px) => setRailWidth(layout.project, px, railTab, sideShown ? narrowWidth : 0),
    ),
    // The narrow width and not the drawn one: the wide column lies over the panes rather than
    // pushing them aside, so it takes nothing the rail could have had (`AMB-D-835`).
    [dragging, layout.project, railTab, sideShown, narrowWidth, tabsW],
  );

  /**
   * Go to the other half of the rail, which is also going to the width that half was left at.
   *
   * **The width follows the half and is not carried across.** A person who widened the git half to
   * read a path did not say anything about how wide they want the folder's names, and a column that
   * kept the number would answer a question they never asked.
   */
  const takeRailTab = useCallback((which: RailTab) => {
    setRailTabState(setRailTab(layout.project, which));
    setRailWidthState(getRailWidth(layout.project, which));
  }, [layout.project]);

  // The edge of whichever width the column is standing on. Dragging the wide one leaves the narrow
  // one where it was, and the other way about: the two answer different questions — how much room
  // reading may take while the work is still in view, and how much it may take while it is being
  // read (`../talk/columns`).
  const dragSide = useMemo(
    () => dragging(
      // The file face's edge is its left one, so the width is how far the pointer is from the right.
      (at) => {
        const px = (rootRef.current?.getBoundingClientRect().right ?? 0) - at;
        const floor = railShown ? railWidth : 0;
        return wide ? clampSideWide(px, floor) : clampSideNarrow(px, floor);
      },
      wide ? setWideWidthState : setNarrowWidthState,
      (px) => (wide
        ? setSideWide(layout.project, px, railShown ? railWidth : 0)
        : setSideNarrow(layout.project, px, railShown ? railWidth : 0)),
    ),
    [dragging, layout.project, railShown, railWidth, wide],
  );

  // The columns this project was left with, read again whenever the rail moves to another project:
  // which of them is open, which half and face each is on, and how wide. They are kept per project,
  // because what one project wants beside its panes is not what the next does (`AMB-D-835`,
  // `AMB-D-1233`, `../talk/columns`). A project nothing has been kept for is drawn with what the
  // device kept before these were per project, and at the default widths.
  useEffect(() => {
    const rail = getRailTab(layout.project);
    const side = getSideShown(layout.project);
    setRailShownState(getRailShown(layout.project));
    setRailTabState(rail);
    setSideShownState(side);
    setTabState(getSideTab(layout.project));
    // A project arrived at with the column closed closes it the way the cross does, taking the faces
    // somebody pressed for with it (`wantSide`).
    if (!side) {
      setHistoryOpen(false);
      setDiffOpen(false);
      setSearchOpen(false);
    }
    // The rail's width is the half this project is on, not the half the last one was on.
    setRailWidthState(getRailWidth(layout.project, rail));
    setNarrowWidthState(getSideNarrow(layout.project));
    setWideWidthState(getSideWide(layout.project));
    // And standing on the narrow step, which is where a project is arrived at: the wide one is asked
    // for by opening a file, and arriving somewhere is not opening one. Files left open on the
    // project come back to their tabs, and the reader says which they want by pressing it.
    setWideState(false);
    // What the column is holding is not touched here at all: each project's files are kept under
    // that project and the face simply draws the one it is on, so moving away leaves them where
    // they are and coming back finds them (`Reading`).
  }, [layout.project]);

  // A window that has shrunk cannot leave a column with the middle's room in it. Each is measured
  // against the other side's floor rather than its drawn width: clamping one narrows it, which would
  // widen what the other is allowed, and two rules chasing each other settle nowhere. The kept width
  // is left alone — what was asked for on a wide screen is what comes back on one.
  useEffect(() => {
    setRailWidthState((px) => clampRailWidth(px));
    setNarrowWidthState((px) => clampSideNarrow(px));
    setWideWidthState((px) => clampSideWide(px));
    // The tabs are in it because unfolding them takes room off the middle exactly as a window
    // dragged narrower does: the width they take comes out before anything else is measured
    // (`../talk/columns`).
  }, [width, tabsCompact]);
  // The paths alone, and a stable one per set of them: the empty frame reads what the agents are
  // traced across off this, and a fresh array every render would send it back to the host on every
  // keystroke elsewhere on the page (`./EmptySlot`).
  const boundPaths = useMemo(() => bound.live.map((one) => one.path), [bound.live]);
  // The project's folders as the rail names them, which is what the picker lists and what the tree
  // is rooted in (`../files/sections`).
  const folderRoots = useMemo(() => sectionsOf(bound.all), [bound.all]);
  // The folder the window is on, read through the same fallback on both sides of the panes: the
  // rail's git half and the history across from it are two readers of one choice (`AMB-D-905`).
  const gitRoot = rootShown(folderRoots, pickedRoot)?.path ?? null;
  const page = layout.page;
  const pages = pageCount(layout);
  // The panes of this project as one list, which is what the reorder is about — the pages are that
  // list laid down in order, so the modal is handed the list and not the page (`../talk/layout`).
  const panes = panesOf(layout, layout.project);

  /**
   * The row every page of the project is laid side by side in, scrolled one page at a time.
   *
   * **Every page stays drawn.** One left is scrolled off the screen rather than hidden or taken down:
   * a terminal opened under `display: none` measures its characters at zero (`AMB-D-860`), and one
   * taken down has to read its output back when the page comes round again (`AMB-D-1028`).
   *
   * **The page number is still the arrangement's.** Every press that moves the reader says which page
   * to be on (`../talk/layout`), and the row is scrolled to it; a swipe is the one move that starts
   * on the row, and the page is written once the row has come to rest on one.
   */
  const trackRef = useRef<HTMLDivElement | null>(null);
  const pageNow = useRef(page);
  pageNow.current = page;
  const projectDrawn = useRef(layout.project);
  useEffect(() => {
    const track = trackRef.current;
    // Another project is another row, and a slide across it would be through pages of the one left.
    const jump = projectDrawn.current !== layout.project;
    projectDrawn.current = layout.project;
    if (!track) return;
    const left = (page - 1) * track.clientWidth;
    if (track.scrollLeft !== left) track.scrollTo({ left, behavior: jump ? "instant" : "smooth" });
  }, [page, pages, layout.project]);
  // A row that changed width keeps the scroll it had in pixels, which is part of one page and part of
  // the next: the page being read is put back square on the screen.
  useEffect(() => {
    const track = trackRef.current;
    if (!track || typeof ResizeObserver === "undefined") return;
    const watch = new ResizeObserver(() => {
      track.scrollTo({ left: (pageNow.current - 1) * track.clientWidth, behavior: "instant" });
    });
    watch.observe(track);
    return () => watch.disconnect();
  }, []);
  // A sideways swipe over a terminal is the row's, not the terminal's. A program that asked for the
  // mouse (`vim` with `mouse=a`) has xterm.js take every wheel and stop it, the sideways part with
  // it, so the row never scrolled under one. The row catches the swipe on the way down and keeps it
  // from the pane; left to itself the browser then scrolls the row, snap and all. A wheel that is
  // mostly up and down goes on to the terminal, whose history it scrolls (`AMB-D-1028`).
  useEffect(() => {
    const track = trackRef.current;
    if (!track) return;
    const swiped = (e: WheelEvent) => {
      if (Math.abs(e.deltaX) > Math.abs(e.deltaY)) e.stopPropagation();
    };
    track.addEventListener("wheel", swiped, { capture: true, passive: true });
    return () => track.removeEventListener("wheel", swiped, { capture: true });
  }, []);
  // Where the row came to rest, as the page being read. It is read once the scrolling has stopped —
  // a page passed on the way to another is not one the reader went to — and a row at rest on the
  // page already in force writes nothing, which is what keeps a scroll this face asked for from
  // coming back round as a second move.
  useEffect(() => {
    const track = trackRef.current;
    if (!track) return;
    let wait: ReturnType<typeof setTimeout> | undefined;
    const rested = () => {
      const across = track.clientWidth;
      if (across === 0) return;
      const at = Math.round(track.scrollLeft / across) + 1;
      if (at === pageNow.current) return;
      setAsking(null);
      setLayout((was) => goPage(was, at));
    };
    const scrolled = () => {
      clearTimeout(wait);
      wait = setTimeout(rested, SCROLL_REST_MS);
    };
    track.addEventListener("scroll", scrolled, { passive: true });
    return () => {
      clearTimeout(wait);
      track.removeEventListener("scroll", scrolled);
    };
  }, []);

  /**
   * The pane being carried and where letting go would put it, or nothing.
   *
   * **The order is not written while the hand is moving.** These panes have terminals running in
   * them, so a page that rearranged under the pointer would carry somebody's output out from under
   * their eyes to show them an arrangement they have not asked for. What moves during the drag is the
   * mark on the pane it would land against (`./TerminalPane`), and the order is written when the
   * press ends.
   */
  const [carried, setCarried] = useState<{ readonly id: string; readonly over: Landing | null } | null>(null);
  /** The pane whose corner is being pulled and the size it would be let go at, drawn as an outline
   *  over the page for the same reason the order is not written yet. */
  const [stretch, setStretch] = useState<{ readonly id: string; readonly size: Size } | null>(null);
  // What the two gestures read while they run, out of a ref because a pointer reports far more often
  // than the screen redraws and neither of them draws the pointer (`./PaneOrder`).
  const pressed = useRef<{ id: string; from: Point; dragging: boolean } | null>(null);
  const at = useRef<Point>({ x: 0, y: 0 });
  const frameAsked = useRef<number | null>(null);
  const letGo = useRef<(() => void) | null>(null);
  // A press outliving the face would leave listeners on a document with no panes to arrange.
  useEffect(() => () => letGo.current?.(), []);

  /**
   * Run a press as a drag: the listeners go on the document, one hit test a frame, and `settle` is
   * handed the point the press ended at.
   *
   * The listeners are the document's rather than the pane's because a pane is redrawn — and a corner
   * is unmounted — the moment anything about the arrangement changes, and a listener on one would be
   * cut off mid-gesture (`AMB-D-775`).
   */
  const dragPane = useCallback((
    e: ReactPointerEvent<HTMLElement>,
    id: string,
    follow: (point: Point) => void,
    settle: (dragged: boolean) => void,
  ) => {
    // The primary button alone. A right-click is the menu's and a middle-click is nobody's.
    if (e.button !== 0) return;
    pressed.current = { id, from: { x: e.clientX, y: e.clientY }, dragging: false };
    at.current = { x: e.clientX, y: e.clientY };
    const move = (ev: PointerEvent) => {
      const on = pressed.current;
      if (on === null) return;
      at.current = { x: ev.clientX, y: ev.clientY };
      if (!on.dragging) {
        if (!draggedFar(on.from, at.current)) return;
        on.dragging = true;
      }
      // Against the selection the terminal below would otherwise take.
      ev.preventDefault();
      if (frameAsked.current !== null) return;
      frameAsked.current = requestAnimationFrame(() => {
        frameAsked.current = null;
        if (pressed.current?.dragging === true) follow(at.current);
      });
    };
    const up = () => {
      const dragged = pressed.current?.dragging === true;
      letGo.current?.();
      settle(dragged);
    };
    letGo.current = () => {
      document.removeEventListener("pointermove", move);
      document.removeEventListener("pointerup", up);
      document.removeEventListener("pointercancel", up);
      if (frameAsked.current !== null) cancelAnimationFrame(frameAsked.current);
      frameAsked.current = null;
      pressed.current = null;
      letGo.current = null;
      document.body.classList.remove("dragging-row");
    };
    document.body.classList.add("dragging-row");
    document.addEventListener("pointermove", move);
    document.addEventListener("pointerup", up);
    document.addEventListener("pointercancel", up);
  }, []);

  /** Take a pane by its row and carry it to another place in the order (`AMB-D-939`). */
  const grabPane = useCallback((e: ReactPointerEvent<HTMLElement>, id: string) => {
    // Where the drag stands, kept beside the state rather than read out of it: what `settle` is
    // handed is where the hand ended up, and a closure over the state would be reading where it was
    // when the press went down.
    let over: Landing | null = null;
    dragPane(e, id, (point) => {
      const on = elementUnder(point, "data-hand");
      const target = on?.dataset.hand;
      const size = target === undefined || target === id
        ? undefined
        : panesOf(layout, layout.project).find((one) => one.id === target)?.size;
      over = on == null || target == null || size === undefined
        ? null
        : { id: target, side: sideOnPane(point, on.getBoundingClientRect(), size), axis: axisOnPane(size) };
      setCarried({ id, over });
    }, (dragged) => {
      setCarried(null);
      if (!dragged || over === null) return;
      const put = over;
      setLayout((was) => reordered(
        was,
        movedWithin(panesOf(was, was.project), id, put.id, put.side),
      ));
    });
  }, [dragPane, layout]);

  /** Pull a pane's corner, and leave it at the size the pointer let go over (`./paneDrag`). */
  const stretchPane = useCallback((
    e: ReactPointerEvent<HTMLElement>,
    id: string,
    spot: { readonly across: number; readonly down: number },
  ) => {
    let size: Size | null = null;
    // The grid of the page this corner is on, which is what a size is a rectangle of: taken as the
    // press goes down, because the corner itself is redrawn under the hand (`./paneDrag`).
    const sheet = e.currentTarget.closest<HTMLElement>(".workspace__page-grid");
    dragPane(e, id, (point) => {
      if (sheet === null) return;
      const grid = sheet.getBoundingClientRect();
      size = sizeStretchedTo(grid, spot, point);
      setStretch({ id, size });
    }, (dragged) => {
      const to = size;
      setStretch(null);
      if (!dragged || to === null) return;
      // The question about where a pane works goes with it, as it does on every other press that
      // moves the panes about: a question left up would be drawn on whatever page this lands on.
      setAsking(null);
      setLayout((was) => resized(was, id, to));
    });
  }, [dragPane]);

  /**
   * Open a file in the reading column, or bring it up where it is already open.
   *
   * The column comes up on the files half wherever it stood and at its wide width: a row pressed for
   * its file is a reader asking to see it, and the next press outside puts the width back
   * (`AMB-D-835`).
   */
  const openFile = useCallback((at: OpenFile) => {
    const key = openKey(at);
    takeReading((was) => ({
      ...was,
      open: was.open.some((one) => openKey(one) === key) ? was.open : [...was.open, at],
      showing: key,
    }));
    takeTab("files");
    wantSide(true);
    setWideState(true);
  }, [takeReading, takeTab, wantSide]);

  /** Bring a file already open up on top. */
  const showFile = useCallback((at: OpenFile) => {
    takeReading((was) => ({ ...was, showing: openKey(at) }));
  }, [takeReading]);

  /**
   * Let one file go, leaving the rest.
   *
   * What comes up in its place is the tab beside it — the one to its right, or its left where it was
   * the last: a reader who closed the file they were reading is left where they were, not at the
   * far end of the row.
   */
  const closeFile = useCallback((at: OpenFile) => {
    const key = openKey(at);
    takeReading((was) => {
      const nth = was.open.findIndex((one) => openKey(one) === key);
      if (nth < 0) return was;
      const left = was.open.filter((one) => openKey(one) !== key);
      // A tab closed is the file let go of, so what it was holding goes with it: opening it again
      // is opening the file, and what would come up otherwise is text from before it was closed.
      const typed = without(was.typed, [key]);
      if (was.showing !== key) return { open: left, showing: was.showing, typed };
      const next = left[nth] ?? left[nth - 1] ?? null;
      return { open: left, showing: next === null ? null : openKey(next), typed };
    });
  }, [takeReading]);

  /**
   * Keep what one file was left holding, or let go of it (`../files/FilesPanel`).
   *
   * **The project is named rather than taken from the face**, because the moment this is said is the
   * moment the file left the screen — and one of the ways it leaves is the reader going to another
   * project. Read off the face, the answer would be filed under wherever they went.
   */
  const keepTyped = useCallback((project: number, at: OpenFile, one: Typed | null) => {
    const key = openKey(at);
    setByProject((was) => {
      const before = was[project] ?? NOTHING_OPEN;
      if (one === null) {
        if (!(key in before.typed)) return was;
        return { ...was, [project]: { ...before, typed: without(before.typed, [key]) } };
      }
      // **A file this column is no longer holding holds nothing.** Closing a tab is the last thing
      // that happens to a file, and the file leaving the screen is what says what it was holding —
      // in that order, so what arrives after the tab has gone is the answer to a question nobody is
      // asking any more.
      if (!before.open.some((file) => openKey(file) === key)) return was;
      return { ...was, [project]: { ...before, typed: { ...before.typed, [key]: one } } };
    });
  }, []);

  /**
   * The files that have gone to the bin, let go of: a file that is not there is not one to hold.
   *
   * It is the project on the screen that lets go, because it is that project's tree the rows were
   * binned from — the column and the tree are both drawn on the one project the face is showing.
   */
  const goneFiles = useCallback((root: string, went: string[]) => {
    // Named through `openKey` rather than spelled out here: the paths arrive joined
    // (`../files/trash`), and a key written by hand beside the one that makes them is a key that
    // matches nothing the moment either is changed.
    const dead = new Set(went.map((one) => openKey({ root, path: [one] })));
    takeReading((was) => ({
      open: was.open.filter((one) => !dead.has(openKey(one))),
      showing: was.showing !== null && dead.has(was.showing) ? null : was.showing,
      typed: without(was.typed, [...dead]),
    }));
  }, [takeReading]);

  // Back to the narrow width on the next press outside the column, wherever it lands: a press on a
  // pane is a reader going back to the work, and a press on the rail is one going back to the list.
  // **Narrow and not closed** — what they pressed says where they are looking, not that they are
  // finished with the file (`AMB-D-835`).
  useEffect(() => {
    if (!wide) return;
    const onDown = (e: PointerEvent) => {
      if (isBlankSpaceClose(e.target as Node, sideRef.current)) setWideState(false);
    };
    document.addEventListener("pointerdown", onDown);
    return () => document.removeEventListener("pointerdown", onDown);
  }, [wide]);

  // A path clicked in a pane. It opens only where it lands inside one of the folders this project is
  // bound to — the same fence the host applies. One that lands outside opens nothing: the pane keeps
  // the characters it drew, and no reader is shown a file from somewhere this face cannot answer for
  // (`AMB-D-747`).
  //
  // **The rail is left where it was.** The file is drawn on the other side of the panes, so a reader
  // following a path out of a pane is shown it without the lists going out from under them
  // (`AMB-D-835`).
  useEffect(() => {
    if (show === null) return;
    // Put down here, before the folders are even read: the ask is about the press a reader has just
    // made, not about one the folders under it might make land later. Left standing, leaving a
    // project and coming back to it would open the file a second time — bringing a closed file back
    // and taking the reading column off the notes (`AMB-T-4812`).
    setShow(null);
    const found = fileUnderAny(boundPaths, show.cwd, show.target);
    if (!found) return;
    openFile(found);
  }, [show, boundPaths, openFile]);

  const rail = (
    <FolderRail
      project={projects.find((one) => one.id === layout.project) ?? null}
      tab={railTab}
      onTab={takeRailTab}
      git={(
        <GitPanel
          projectId={layout.project}
          root={gitRoot}
          onHistory={(path) => openHistory(
            path === undefined || gitRoot === null ? null : { root: gitRoot, path },
          )}
          onPrefix={setGitPrefix}
          onHandOver={handOver}
          // The same gesture the tree's rows are taken up by, so a changed path can be carried to a
          // pane as readily as a name can — and, inside the half, from one of git's lists to the
          // other (`../files/handDrag`).
          onCarry={carry}
          // The half's own folder, because that is the one its rows are spelled from — and the
          // reading column is where a conflicted file is settled (`../files/GitPanel`).
          onRead={gitRoot === null ? undefined : (path) => openFile({ root: gitRoot, path })}
          onPicked={setDiffPick}
          onDiff={openDiff}
        />
      )}
      triggers={layout.project === null ? null : <RailTriggers projectId={layout.project} />}
      picker={layout.project === null ? null : (
        <RootPick
          projectId={layout.project}
          sections={folderRoots}
          // Read through the same fallback the tree reads it through, so the name on the control is
          // the name of the folder actually drawn (`../files/sections`).
          root={rootShown(folderRoots, pickedRoot)?.path ?? ""}
          onRoot={setPickedRoot}
        />
      )}
      folders={
        <FolderTree
          projectId={layout.project}
          root={pickedRoot}
          reading={reading}
          onRead={openFile}
          onGone={goneFiles}
          onHandOver={handOver}
          onCarry={carry}
          onHistory={(path) => {
            if (gitRoot !== null) openHistory({ root: gitRoot, path });
          }}
          onPrefix={setGitPrefix}
        />
      }
    />
  );

  /**
   * Draw one page: its panes on the grid, and the empty frame or the strip that is its way in.
   *
   * Everything on it is read off that page alone, and the corner of a pane is measured against the
   * grid it stands on (`stretchPane`), so what leans here on which page is the one showing is the
   * question about where a pane works, which is asked on that one, and what the others are kept from:
   * being reached, and reading their launches again (`../core/visible`).
   */
  const drawPage = (one: number) => {
    const slots = slotsOf(layout, one);
    // Where a pane opened on this page would land, and at what size — null where it does not fit. It
    // is where the empty frame is drawn, and the page saying whether it has room at all
    // (`../talk/layout`). The question about where a pane works stands in its place while it is up,
    // because that is where the answer appears: a question drawn anywhere else is one the reader has
    // to go and find.
    const spare = landingOn(layout, one);
    // Where the pane being pulled stands on this page, which is where the outline is drawn from. It
    // is read off the page rather than kept with the press: the corner is let go of at a size and the
    // spot it was pulled from is the one it still holds.
    const stretchAt = slots.find(({ frame }) => frame.id === stretch?.id);
    // A page is one grid whatever is on it — twelve cells across and two down — and each pane is
    // placed on it by the rectangle its size comes to (`../talk/layout`). What is left over stays
    // blank: a hole is where the next pane did not fit, and a grid that closed up around it would
    // move the panes a reader is watching.
    return (
      <div
        key={one}
        className={`workspace__page-grid${spare === null ? " workspace__page-grid--add" : ""}`}
        aria-current={one === page ? "page" : undefined}
        // A page scrolled off the screen is still drawn, and nothing on it is the reader's to reach
        // until the row has come to rest on it: not by Tab, not by a press, and not by a screen
        // reader listing what is on the window.
        inert={one !== page}
      >
        {/* Nothing until the arrangement has been read back, and nothing while the face has been
            told there are projects but not yet which one it is on. **A machine with no project at
            all is not that**: the way in is what this page draws, and a page that waited for a
            project would be waiting for the thing the press is about to make (`AMB-T-4358`). */}
        {!settled || (layout.project === null && projects.length > 0)
          ? null
          : (
            <>
              <RefNavProvider value={ledgerNav}>
              <VisibleProvider visible={one === page}>
              {slots.map(({ frame, across, down }, slot) => {
                // The name the terminal in this place goes by: the place's own, or on a launch's
                // pane the seat's in front (`../talk/layout`'s `terminalOf`).
                const terminal = terminalOf(frame);
                // The step this place is standing on, where it is a run's (`../talk/automationStep`).
                const step = steps.get(terminal);
                // Or the built-in Amenbo is carrying out there instead (`builtinArrived`).
                const builtin = step === undefined ? builtins.get(terminal) : undefined;
                // Whichever of the two the row above the pane is about.
                const on = step ?? builtin;
                // The run's card, where what its last step left to be read goes to this pane
                // (`tail` below): a pane with no step arrived, or one whose run failed.
                const card = frame.run === null ? undefined : runCardOf.get(frame.run);
                const kept = on === undefined || card?.status === "failed" ? card : undefined;
                return (
                <TerminalPane
                  // A run's pane is keyed by the step as well as by the place, which is what swaps
                  // the terminal: the place is the same one and what is drawn in it is taken down
                  // and built again. Keyed by the place alone, the emulator would be handed a
                  // second session to draw while still holding the first one's screen.
                  //
                  // A built-in's card and a script's terminal are keyed by their step as well, for
                  // the same reason (`AMB-T-5550`): the row above the card is put up once per pane,
                  // and the steps of one spot follow one another there. Its start and its end are the
                  // same step, so the card is written over, not built again, between them
                  // (`builtinPanes`).
                  //
                  // A launch's pane is keyed by the seat in front too: another seat put there is
                  // another terminal in the same place (`seatedIn`).
                  key={`${frame.id}/${terminal}${step !== undefined
                    ? `:${step.runStep}`
                    : builtin !== undefined ? `:builtin:${builtinPanes.current.get(terminal)}` : ""}`}
                  frame={frame.id}
                  terminal={terminal}
                  launch={frame.launch}
                  // Where this pane sits on the page's grid, worked out from the order rather than
                  // held against the pane (`../talk/layout`).
                  at={gridAt(frame.size, across, down)}
                  // The lamp above the pane is told apart by where the pane sits, not by which
                  // pane it is (`../talk/moving`).
                  hue={hueOf(slot)}
                  project={frame.project}
                  names={names}
                  start={{
                    // The terminal's own name, which the host keeps a provider's home and the
                    // frame's name against (`crate::pane_home`) — the seat's run on a launch's pane,
                    // so no two seats share a home.
                    frame: terminal,
                    session: frame.session,
                    // A step's terminal was started by the host and is on the frame's session
                    // already (`stepArrived`); what is started here is only what a person opens
                    // in the run's place after it, on a session of its own.
                    fresh: step !== undefined,
                    runStep: step?.runStep ?? null,
                    // Nothing on this face takes up a terminal it was not given: which session
                    // belongs where is answered once, as the face comes up, and a pane left to
                    // guess would take the one running terminal off whichever pane had it.
                    adopt: false,
                    // Where the step runs, and who carries it out: both are the run's answer for
                    // this step — who carries it out being what was chosen where its action is
                    // placed, in the saved version the step was read from — and neither is asked of the reader
                    // (`amenbo_core::ops::automation_step`).
                    cwd: step?.folder ?? frame.folder,
                    agent: step?.agent ?? startWith.current.get(frame.id) ?? null,
                    // What this place comes back on, where it came back holding a way in
                    // (`../talk/layout`). It is the row's own agent and not a fresh choice: the
                    // reader answered this a run ago.
                    resume: frame.resumes ? frame.agent : null,
                    // A script step's terminal is taken up and never written into (`AMB-D-1016`).
                    readOnly: builtin?.program !== undefined,
                  }}
                  run={sayOf(frame)}
                  expected={expected}
                  builtin={builtin ?? null}
                  // What the run's last step left to be read — a script's output (`AMB-D-1016`), or
                  // the screen of an agent's step that failed the run — kept on the run, for a pane
                  // with no step arrived and its terminal gone. A failed run's goes to the pane with
                  // its step's terminal up too: it stands in for that terminal once its program ends.
                  tail={kept?.outputTail ?? null}
                  tailCode={kept?.exitCode ?? null}
                  // A place that came back holding a way into what was running in it is opened
                  // without being pressed — that press is what `AMB-D-869` is about.
                  // A run's pane is never pressed to open: the step arrived by itself, and a way
                  // in drawn on it would be a button nobody is there to press.
                  autoStart={frame.session !== null || startNow.current.has(frame.id) || frame.resumes || step !== undefined ||
                    builtin?.program !== undefined}
                  focused={layout.focus === frame.id}
                  landed={landed === frame.id}
                  offered={overFrame === frame.id}
                  held={carried?.id === frame.id}
                  goes={carried?.over?.id === frame.id
                    ? { side: carried.over.side, axis: carried.over.axis }
                    : null}
                  // A pane on its own is already in order and has nothing to be carried past, so
                  // the row is not a handle on a project with one pane.
                  onGrab={panes.length > 1 ? (e) => grabPane(e, frame.id) : undefined}
                  onStretch={(e) => stretchPane(e, frame.id, { across, down })}
                  size={frame.size}
                  // A seat pressed among this pane's roles (`./RunPicture`): another seat of the same
                  // launch, put in front in this same place (`seatedIn`) — one launch is one pane. Only
                  // a launch's pane lists seats, so no other pane is handed this.
                  onGoToRun={frame.launch === null ? undefined : (run) => {
                    setLayout((was) => focusOn(seatFront(was, frame.id, run), frame.id));
                  }}
                  onSize={(to) => {
                    // As the corner does on letting go: the question about where a pane works
                    // would otherwise stand on whatever page this lands on.
                    setAsking(null);
                    setLayout((was) => resized(was, frame.id, to));
                  }}
                  onOpened={opened}
                  onPath={pathClicked}
                  onSaid={(statement) => {
                    if (statement.cwd) {
                      setLayout((was) => movedTo(was, statement.session, statement.cwd!));
                    }
                  }}
                  // A script's terminal stays on the frame once its program has ended: the host keeps
                  // it for the pane to read until the next step takes it away (`crate::pty`).
                  onClosed={(session) => {
                    if (builtin?.program !== undefined) return;
                    // A seat's terminal is gone for when the seat is put in front again, too.
                    if (frame.launch !== null && frame.run !== null && seats.current.get(frame.run)?.session === session) {
                      seats.current.set(frame.run, { ...seats.current.get(frame.run)!, session: null });
                    }
                    setLayout((was) => closedIn(was, session));
                  }}
                  onDrop={(id) => {
                    if (frame.launch !== null) droppedLaunches.current.add(frame.launch);
                    setLayout((was) => closedFrame(was, id));
                    startNow.current.delete(id);
                    startWith.current.delete(id);
                    // A run's pane takes its step with it. Its run is over — the pane cannot be taken
                    // away before (`./TerminalPane`) — and a step left here would put the row back the
                    // moment a pane of that id stood again. A launch's pane takes every seat's with it:
                    // the launch was stopped on the way out, or had ended already.
                    const terminals = frame.launch === null
                      ? [id]
                      : [...seats.current].flatMap(([run, seat]) => {
                        if (seat.launch !== frame.launch) return [];
                        seats.current.delete(run);
                        roundsOf.current.delete(run);
                        return [runFrameId(run)];
                      });
                    if (frame.run !== null && !terminals.includes(terminal)) terminals.push(terminal);
                    setSteps((had) => terminals.reduce((left, one) => droppedFrom(left, one), had));
                    setBuiltins((had) => terminals.reduce((left, one) => droppedFrom(left, one), had));
                    for (const one of terminals) builtinPanes.current.delete(one);
                  }}
                  onName={named}
                  onFocus={(id) => setLayout((was) => focusOn(was, id))}
                  onRow={paneRow}
                  written={frame.written}
                  inserted={frame.inserted}
                  onWrite={(id, text, put) => setLayout((was) => writing(was, id, text, put))}
                  composeOpen={frame.composeOpen}
                  onFold={(id, open) => setLayout((was) => folding(was, id, open))}
                />
                );
              })}
              </VisibleProvider>
              </RefNavProvider>
              {/* What the corner would leave this pane at, drawn from where the pane stands now.
                  The pane itself is untouched until the press ends: it holds a terminal, and one
                  that was resized on every report of the pointer would be telling the program in
                  it a new width dozens of times for one gesture (`./paneDrag`). */}
              {stretch !== null && stretchAt !== undefined && (
                <div
                  className="workspace__stretch"
                  aria-hidden="true"
                  style={gridAt(stretch.size, stretchAt.across, stretchAt.down)}
                />
              )}
              {asking !== null && one === page && (
                <FolderChoice
                  at={spare === null ? undefined : gridAt(spare.size, spare.across, spare.down)}
                  folders={bound.live}
                  onPick={(folder) => openPane(layout.project!, folder, asking.agent)}
                  // With no project the folder raises one; with a project it is bound to that one.
                  // There is no list either way, so the question standing here is a refusal from
                  // the last press and the same way in under it.
                  onBind={() => (layout.project === null
                    ? raiseFirstProject(asking.agent)
                    : bindFirstFolder(layout.project, asking.agent))}
                  note={asking.note}
                />
              )}
              {/* One empty frame, exactly where the next pane would land and at the size it would
                  be, and none at all on a page the next pane does not fit: it is this page saying
                  it has room (`./EmptySlot`, `../talk/layout`). */}
              {asking === null && spare !== null && (
                <EmptySlot
                  at={gridAt(spare.size, spare.across, spare.down)}
                  folders={boundPaths}
                  project={layout.project}
                  onOpen={(agent) => askToOpen(layout.project, agent)}
                />
              )}
              {/* A full page draws no empty frame — there is no gap to draw — so the way in is put
                  beside the panes instead, as a strip too thin to cost one of them its place. It
                  is the only way in a full page has, and it is on the face the page filled up on:
                  it goes to where the room is, bringing a page into being where every one of them
                  is full (`../talk/layout`). */}
              {asking === null && spare === null && (
                <button
                  className="workspace__addstrip"
                  title={t("face.openHere")}
                  aria-label={t("face.openHere")}
                  onClick={askForRoom}
                >
                  <Icon name="plus" />
                </button>
              )}
            </>
          )}
      </div>
    );
  };

  return (
    <div
      className="workspace"
      ref={rootRef}
      style={{
        "--tabs-w": `${tabsW}px`,
        "--rail-w": `${railWidth}px`,
        "--side-w": `${sideWidth}px`,
      } as CSSProperties}
    >
      {/* The question git puts to the person when it needs a password and has no terminal to ask in
          (`../files/GitAsk`). It stands with the face rather than with the window, because the face
          is what runs git and it is in one window or the other (`AMB-D-753`). */}
      <GitAsk />
      <div className="workspace__bar">
        {/* Two windows or one, from whichever of them the reader is in. The press says nothing about
            the arrangement: what goes with the workspace is the face whole, and the face is drawn
            from what this device keeps (`../talk/layout`). The mark is the same either way, because
            what it draws is the arrangement the control is about and not the direction of this
            press — which is what the words beside it say. */}
        <button className="workspace__action" onClick={() => onWindow()}>
          <Icon name="newWindow" /> {t(ownWindow ? "face.merge" : "face.splitOut")}
        </button>
        {/* The folder panel's way in, and its way out. Both are on this row: a column nobody can
            close goes on taking width from the panes on a small screen, and one closed with no way
            back is worse than one that never closed. **It is not the way
            to fold the project tabs** — those are at the edge and carry their own control, and one
            press doing both would take away the pair a reader is most likely to want: the tabs
            compact with the folders open (`AMB-D-838`). */}
        <button
          className={`workspace__action${railShown ? " workspace__action--on" : ""}`}
          onClick={() => wantRail(!railShown)}
          aria-expanded={railShown}
          // The panel is what it opens, and the folders are what it is called: what the column holds
          // now is the tree, and nothing else on this row says so.
          aria-label={t("face.railFolders")}
          title={t("face.railFolders")}
        >
          <Icon name="menu" />
        </button>
        {/* The way to carrying a pane onto another page (`./PaneOrder`). It is beside the pages
            because both are about where a pane is, and **it follows them**: a move within a page is
            made on the page itself now (`./paneDrag`, `AMB-D-939`), so on a project with one page
            there is nothing left for the modal to do that the page cannot. A control offering it
            anyway would be a press to find that out. **It counts the pages the panes fill**, not the
            one `addPane` may have brought into being: a page nobody has opened anything on is the
            asking, and the modal draws no such page (`../talk/layout`). */}
        {filledPages(layout) > 1 && (
          <button
            className="workspace__action"
            onClick={() => { setAsking(null); setOrdering(true); }}
            aria-label={t("face.order")}
            title={t("face.order")}
          >
            <Icon name="reorder" />
          </button>
        )}
        {/* The pages of this project, as a row of the digits that reach them. **A project with one
            page draws none of it**: a single page nobody can go anywhere from is a control that says
            only where the reader already is. */}
        {pages > 1 && (
          <nav className="workspace__pages" aria-label={t("face.pages")}>
            {Array.from({ length: pages }, (_, i) => i + 1).map((one) => (
              <button
                key={one}
                className={`workspace__page${page === one ? " workspace__page--on" : ""}`}
                // Going to a page, not turning something on: the one showing is the current page.
                aria-current={page === one ? "page" : undefined}
                title={tf("face.page", { n: one })}
                onClick={() => { setAsking(null); setLayout((was) => goPage(was, one)); }}
              >
                {one}
              </button>
            ))}
          </nav>
        )}
        {note !== null && <span className="workspace__note">{note}</span>}
        {/* The way to the reading column, at the far end because it is about the other side of the
            screen. It opens the column and closes it again, and what comes up is the face the
            reader left up.

            **Which face is not asked here any more.** The column holds the draft page and the open
            files on one row of tabs, and that row is the switch: it is the only control that can
            also say which files are open, and a second one saying half of the same thing leaves a
            reader looking for the right one (`../files/FilesPanel`). What was here said
            "folder" in one language after the folder had moved to the rail, which is what a control
            drifts into when the thing it opens has changed under it. */}
        <div className="workspace__sides">
          {/* What starts on its own in every project, and the press that holds it all (`./TriggerChip`).
              It is on this side because it is about none of the panes in the middle. */}
          <TriggerChip list={triggerList} />
          <button
            className={`workspace__action${sideShown ? " workspace__action--on" : ""}`}
            onClick={() => wantSide(!sideShown)}
            aria-expanded={sideShown}
          >
            <Icon name="document" />
            {t("files.side")}
          </button>
        </div>
      </div>
      {/* While every project's triggers are held, the band that says so and resumes them
          (`./TriggerHoldBanner`). It is under the bar, over everything else, because the hold is
          about every project and not the one on the screen. */}
      <TriggerHoldBanner list={triggerList} />
      <div className="workspace__body">
        {/* The projects, at the edge of everything else because that is what they hold (`AMB-D-838`).
            It is drawn whatever the columns beside the panes are doing: it is the one column here
            that cannot be put away. Its edge is dragged like theirs while the names are drawn; folded,
            there is no edge to take hold of, because what is left is the mark and a mark is one size
            (`AMB-D-848`). */}
        <div className="workspace__column workspace__column--tabs">
          <ProjectTabs
            layout={layout}
            projects={projects}
            triggers={triggersOn}
            held={triggerList?.allProjectsHold !== undefined}
            compact={tabsCompact}
            onCompact={wantCompact}
            onProject={takeProject}
          />
          {!tabsCompact && (
            <div
              className="workspace__grip workspace__grip--tabs"
              role="separator"
              aria-orientation="vertical"
              title={t("pane.resize")}
              onPointerDown={dragTabs}
            />
          )}
        </div>
        {/* The rail, with the panes beside it. The edge between the column and them is where its
            width is dragged. */}
        {railShown && (
          <div className="workspace__column workspace__column--rail">
            {rail}
            <div
              className="workspace__grip workspace__grip--rail"
              role="separator"
              aria-orientation="vertical"
              title={t("pane.resize")}
              onPointerDown={dragRail}
            />
          </div>
        )}
        {/* The panes, and over their lower right corner the notice a minute before a trigger starts
            one (`./TriggerSoonNotice`). It is held by a box of its own so it stays put while the
            pages scroll under it, and keeps clear of the file face beside them. */}
        <div className="workspace__main">
          <div className="workspace__track" ref={trackRef}>
            {Array.from({ length: pages }, (_, i) => i + 1).map(drawPage)}
          </div>
          <TriggerSoonNotice />
        </div>
        {/* The file face, a column on the other side of the panes. It is closed from its own cross
            and opened again from the top row: whichever way it went away, the way back is in front
            of the reader (`../files/FilesPanel`). */}
        {sideShown && (
          <div
            className={`workspace__column workspace__column--side${
              wide ? " workspace__column--wide" : ""}`}
            ref={sideRef}
          >
            <div
              className="workspace__grip workspace__grip--side"
              role="separator"
              aria-orientation="vertical"
              title={t("pane.resize")}
              onPointerDown={dragSide}
            />
            <FilesPanel
              projectId={layout.project}
              onOpenLedger={onOpenLedger}
              tab={tab}
              onTab={takeTab}
              open={open}
              reading={reading}
              typed={typed}
              // Under the project drawn at the moment the panel says so, which is the project the
              // file it is talking about was opened under (`keepTyped`).
              onTyped={(at, one) => {
                if (layout.project !== null) keepTyped(layout.project, at, one);
              }}
              onPick={showFile}
              onCloseTab={closeFile}
              onBack={() => { if (reading !== null) closeFile(reading); }}
              // A file binned from the reading column is one the tree in the rail is about to stop
              // drawing too, and the column has to let go of it either way.
              onGone={goneFiles}
              onClose={() => wantSide(false)}
              wide={wide}
              onWide={setWideState}
              gitRoot={historyOnly?.root ?? gitRoot}
              gitPrefix={gitPrefix}
              history={historyOpen}
              diff={diffOpen}
              search={searchOpen}
              searchRoot={gitRoot}
              goTo={goTo}
              onWent={() => setGoTo(null)}
              onOpenAt={(one, line) => {
                setGoTo({ key: openKey(one), line });
                openFile(one);
                takeTab("files");
              }}
              diffPick={diffPick}
              historyOnly={historyOnly?.path ?? null}
              onHistoryOnly={(one) => setHistoryOnly(
                one === null || gitRoot === null ? null : { root: gitRoot, path: one },
              )}
              onFileHistory={(root, path) => openHistory({ root, path })}
              onHandOver={handOver}
            />
          </div>
        )}
      </div>
      {/* Putting the panes in order, over the face rather than on it: what is dragged in here is a
          proposal, and the panes on the page behind go on running untouched until it is pressed for
          (`AMB-D-853`). It is drawn from the list as it stands each time it opens, so a modal backed
          out of leaves nothing behind. */}
      {ordering && (
        <PaneOrder
          panes={panes}
          names={names}
          rows={rows.current}
          sayOf={sayOf}
          onClose={() => setOrdering(false)}
          onOrder={(order) => {
            setLayout((was) => reordered(was, order));
            setOrdering(false);
          }}
        />
      )}
    </div>
  );
}
