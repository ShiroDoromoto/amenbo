import { memo, useCallback, useEffect, useMemo, useRef, useState, type CSSProperties, type PointerEvent } from "react";
import { createPortal } from "react-dom";
import { dataAdapter } from "../mock/adapter";
import { useStore } from "../store/store";
import type { Status, TaskCard } from "../mock/types";
import {
  BlockedChips, CloseTaskModal, DueChip, FacetAvatar, PremiseChangedChip, PriorityDot, StatusSelect, TaskIdChip,
} from "../components/atoms";
import { isClosed, STATUS_COLUMNS } from "../core/status";
import { Pager, usePageOffset, usePageWindow } from "../components/Pager";
import { NO_TASKS, useHeldTaskPage, useTaskPage, useTaskSearchIds, type TaskPage } from "../core/reads";
import { asTyped, isEnterSubmit } from "../core/keys";
import { useSingleFlightPerKey } from "../core/singleFlight";
import { FirstLoop } from "../components/FirstLoop";
import { TaskRoleChip } from "../components/TaskRoleChip";
import { AgentHookWiringRow, useAgentHookWiring } from "./AgentHookWiringRow";
import { LinkFolderNotice } from "./LinkFolderNotice";
import { pickBoardNotice } from "./boardNotice";
import { DROP_ATTR, useCardDrag } from "./boardDrag";
import { useBoundFolders } from "../core/boundFolders";
import { inTauri } from "../core/snapshot";
import { axesFor } from "../core/appliesTo";
import { DecisionsScreen } from "./DecisionsScreen";
import { CalendarView } from "./CalendarView";
import { TimelineView } from "./TimelineView";
import { errText, statusLabel, t, tf, viewLabel } from "../core/i18n";
import type { ComposeTarget } from "../shell/AppShell";
import {
  filterDimensions, parseRefQuery, passesFilters, selectionFilter, selectionKey,
  type DimAssignments, type FilterSelection,
} from "../core/filters";
import { fetchProjectDimensionAssignments } from "../core/mutations";
import { useQuery } from "../core/query";
import { DimensionManager } from "./DimensionManager";
import { BOARD_FLIP, useBoardFlip } from "./boardFlip";
import { BOARD_COLUMN_CAP } from "./boardLayout";
import { chainColumn, chainStep, type ChainLink } from "./boardChains";
import { cardChips, type CardChip } from "./cardChips";
import { listLines } from "./listChains";
import { linesWidth, ListRowLines } from "./ListRowLines";
import { ErrorNote } from "../components/ErrorNote";
import { Icon } from "../components/Icon";

type View = "list" | "board" | "calendar" | "timeline";
const VIEWS: View[] = ["list", "board", "calendar", "timeline"];

// Stable empty map for the instant before the assignment read comes back (and in the browser mock, where it
// stays empty). A fresh `{}` per render would re-render every card for nothing.
const NO_ASSIGNMENTS: DimAssignments = {};

// Rank of the todo column: what can be reserved now comes first. Ties keep `order_key` — sort is stable, so
// the waiting cards follow further down the same column, `BlockedChips` and all, rather than moving to a column
// of their own. On a board nothing narrows, tasks that wait on each other are then gathered from this rank
// (`chainColumn`). Only todo is ranked this way: in_progress is already reserved, so readiness has nothing left
// to say about it, and blocked is a physical stop rather than a premise the reader clears by taking the card.
function byReadyFirst(a: TaskCard, b: TaskCard): number {
  if (a.ready === b.ready) return 0;
  return a.ready ? -1 : 1;
}
// Which cards the status board lets go of: a task still being created has no status to move (`AMB-D-846`),
// so its card takes no drag rather than being dropped into a refusal. Module-level, so the columns' memo
// holds across a re-render.
const movableStatus = (t: TaskCard) => !t.draft;
// How many cards the closed column stacks. What has ended grows without bound as time passes, so the column
// carries only the most recent N and sends the rest to the list view through the "see closed in list" affordance.
const DONE_COLUMN_CAP = 20;

// What the closed column draws: its first cards, and the two counts its head carries — the done as the
// column's count, and the rejected beside it (`AMB-D-397`).
type ClosedColumn = { cards: TaskCard[]; done: number; rejected: number };
// For the columns that are not chained: the closed one, which stays newest completion first, and every column
// while a filter or a search narrows the board.
const NO_LINKS: ReadonlyMap<number, ChainLink> = new Map();

// The task named by its number goes ahead of the rest, which keep the order they came in (the sort is stable).
function pinnedFirst(tasks: TaskCard[], pin: number | null): TaskCard[] {
  return [...tasks].sort((a, b) => Number(Number(b.id) === pin) - Number(Number(a.id) === pin));
}

// The column from the two heads core read: the done newest first, then the rejected below them. A pinned task
// is drawn first even when it is a rejected one, which a full head of done would otherwise push past the cap.
function closedFromHeads(done: TaskPage, rejected: TaskPage, pin: number | null): ClosedColumn {
  return {
    cards: pinnedFirst([...done.tasks, ...rejected.tasks], pin).slice(0, DONE_COLUMN_CAP),
    done: done.totalMatched,
    rejected: rejected.totalMatched,
  };
}

// The other columns must not grow the DOM without bound either: the same cap-plus-affordance the closed column
// uses keeps every task from being mounted (see BOARD_COLUMN_CAP in ./boardLayout).

/**
 * The board surface for one project: the view switcher (list/board/…) plus the tasks/decisions tabs. The initial
 * view is the project's default (`project.view`, persisted from the settings screen); switching views from the
 * header is transient and does not rewrite `project.view`. Tasks are fetched one project at a time via task_page
 * (the whole store is never held). The list and the timeline (`TimelineView`) read the one page they show, the
 * calendar the first tasks of each day it shows (`CalendarView`), and the board's closed column its counts and
 * its newest `DONE_COLUMN_CAP` cards, all with the filter chips written into core's query. On the board's open
 * columns the chips are layered on client-side (bounded by what is open in the project).
 *
 * **The search is core's, not the client's.** A task ref (`AMB-T-<n>`, the bare `#<n>` / `T-<n>`, or — this
 * box reading the task side — a number alone) pins that task without asking core at all. The pin is added
 * rather than substituted (`AMB-D-833`): the query still goes to `task_search`
 * ({@link useTaskSearchIds}) and comes back as the ids to narrow the tasks by, in core's query for every
 * view, so a number written in someone's notes reaches them beside the task it names. It has to: the word index spans
 * five faces — title, notes, raw comment bodies, the labels the task was placed on, and the names of what is
 * attached to it — and a card carries only the first two (a comment is a count here, not a body). The term
 * goes over structurally rather than through this page's filter, so a phrase survives the trip: the filter
 * grammar carries no words, and splits on whitespace besides.
 *
 * The drag-end handler is
 * a stable reference (a fresh one per render would defeat the cards' memo). A drop onto a column sets status, and
 * even when the write layer rejects a reservation (todo→in_progress) the card's column is drawn from the status
 * in the source of truth, so it does not move — no optimistic update, and nothing to roll back.
 */
export function BoardScreen({
  projectId, headerSlot, selectedTaskId, onSelectTask, selectedDecisionId, onSelectDecision, onComposeTask, onOpenSettings,
  onStartTerminal, onOpenAutomations, openDimensionAt,
}: {
  projectId: number;
  // Where the project header (toolbar) is drawn. It is portalled into AppShell's full-width header row, so the
  // right pane sits below the header. Null only while the slot is undetermined (before the first commit).
  headerSlot: HTMLElement | null;
  selectedTaskId: number | null;
  onSelectTask: (id: number) => void;
  selectedDecisionId: number | null;
  onSelectDecision: (id: number | null) => void;
  onComposeTask: (target: ComposeTarget) => void;
  onOpenSettings: () => void;
  /** Work in this folder, in this project, in the terminal — the first loop's one move, carried out
   *  by the shell (`../shell/AppShell`). */
  onStartTerminal: (project: number, dir: string) => void;
  /** Open the automations screen with this project picked (`./AutomationsScreen`, `AMB-D-992`). */
  onOpenAutomations: () => void;
  /** Arrive with the classification panel open on this axis (`RefNav.openDimension`). `nth` tells one
   *  arrival from the next, so pressing the same axis again opens the panel again. */
  openDimensionAt?: { dimension: number; nth: number };
}) {
  const store = useStore();
  const [view, setView] = useState<View>(() => dataAdapter.getProject(projectId)?.view ?? "board");
  // The tasks surface (list/board/…) or the decisions one. Decisions shows only what sits under this project.
  const [tab, setTab] = useState<"tasks" | "decisions">("tasks");
  const [sel, setSel] = useState<FilterSelection>({});
  // Whether the filters are open. Closed is where a board starts: the values of every axis do not fit on a
  // line, and a reader who is not narrowing anything should be given that room for the tasks (`AMB-D-654`).
  const [filtersOpen, setFiltersOpen] = useState(false);
  const [dimMgrOpen, setDimMgrOpen] = useState(false);
  // The axis the panel was opened on from outside, which it scrolls to and marks. A press on the board's
  // own button opens it on none.
  const [dimMgrFocus, setDimMgrFocus] = useState<number | null>(null);
  useEffect(() => {
    if (!openDimensionAt) return;
    setDimMgrFocus(openDimensionAt.dimension);
    setDimMgrOpen(true);
    // Watched by its fields rather than by the object the caller hands in.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [openDimensionAt?.nth, openDimensionAt?.dimension]);
  // Free-word search, run by core over every face the word index carries (see the doc comment above).
  // Incremental, and ANDs with the filter chips.
  const [search, setSearch] = useState("");
  // Where a card let go over a column goes. The column key is the status it stands for, and it is the
  // only thing the gesture knows about the board — what is under the pointer is a `data-` attribute,
  // not a React tree (`./boardDrag`).
  //
  // Nothing here asks whether the write would change anything: a card let go where it already was
  // never reaches this, because the gesture compares the column it came from with the one it landed
  // on and says nothing when they are the same.
  //
  // The done column is the one drop that does not write on landing: a task is done with its report
  // (`AMB-D-963`), so letting a card go there asks for the report first, the way the pull-down does. The
  // card stays in the column it came from until the report is given, and cancelling writes nothing.
  const [finishing, setFinishing] = useState<number | null>(null);
  // A card stays in the column it came from until its move lands, so it can be taken and let go again before
  // then — and that is the same write twice. One move per card at a time; other cards move freely.
  const moveOnce = useSingleFlightPerKey<number>();
  const dropOn = useCallback((column: string, id: number) => {
    if (column === "done") setFinishing(id);
    else moveOnce(id, () => store.setStatus(id, column as Status));
  }, [store, moveOnce]);
  // Dragging a card is pointer events now, not HTML5 drag: the OS handler that lets a file be dropped
  // on the window swallows the latter on two of the three operating systems (`./boardDrag`, `AMB-D-775`).
  const drag = useCardDrag(dropOn);
  // Where a card already is: its own status, and not the column it is drawn in — the done column
  // draws the rejected too (`AMB-D-397`).
  const statusHome = useCallback((card: TaskCard) => card.status, []);
  // The board surface, for the move flourish. useBoardFlip is inert outside Tauri and when its flag
  // is off.
  const boardRef = useRef<HTMLDivElement>(null);
  const armMove = useBoardFlip(boardRef, drag.draggingId);
  // What this project has left to wire. Read here rather than inside the row, because whether the row is
  // standing is one of the inputs to which notice the board draws (see `notice` below).
  const wiring = useAgentHookWiring(projectId);
  // The project's folders, for the same reason: whether it has one an AI could be started in decides
  // which notice is drawn, and the first loop needs the folder itself to speak about.
  const folders = useBoundFolders(projectId);
  // The status pull-down on a card is a local move we do want to animate (unlike a drag): arm the flourish just
  // before the write, so the card slides to its new column. A stable ref, to keep the cards' memo intact.
  const setStatusAnimated = useCallback((id: number, status: Status, reason?: string) => {
    moveOnce(id, () => {
      armMove();
      return store.setStatus(id, status, reason);
    });
  }, [armMove, store, moveOnce]);
  const project = dataAdapter.getProject(projectId);
  const rawQ = search.trim();
  // This box searches tasks, so a number with no type code on it is a task ref (`AMB-D-833`) — the side
  // the decisions list reads the other way.
  const ref = parseRefQuery(search, "task");
  // The words are asked for whether or not the query is also a ref: the pin sits on top of what they
  // match, it does not stand in for it. `null` back from the hook is "nothing was asked", which is not the
  // same as "nothing matched".
  const { hits, error: searchError } = useTaskSearchIds(projectId, rawQ);
  // The pinned task is kept whatever the words did, and drawn ahead of them — in the flat list it is the
  // first row, and in the closed column the first card.
  const pinnedId = ref?.space === "task" ? ref.num : null;
  const searched = { ids: hits && [...hits], pin: pinnedId };
  // What has closed grows without bound, so the board does not read it whole, searched or not: the closed
  // column is read as its counts and its first DONE_COLUMN_CAP cards (`closed`, below), and `openRead` holds
  // only what is open. What a search found goes into those reads, and their last answer stands until the next one
  // arrives, so the columns do not blink out between two keystrokes.
  // The list, the calendar and the timeline read for themselves (`listRead`, below, `CalendarView` and
  // `TimelineView`). A Hook cannot be skipped, so a read the view does not use asks for the count alone, which
  // is the same read as `projectSize`.
  const listing = view === "list";
  const boarding = view === "board";
  const count = { projectId, limit: 0 };
  const openRead = useHeldTaskPage(
    boarding ? { projectId, sort: "order", filter: "done:false", ...searched } : count,
  );
  // Whether the project holds anything at all, asked of the store rather than of `openRead`, which
  // is the open part only.
  const { totalMatched: projectSize } = useTaskPage(count);
  // The board is the task side, so an axis narrowed to decisions is not one of its axes at all
  // (`AMB-D-789`) — filtered once, here, and everything downstream follows: the filter chips, the
  // cards' own chips and the assignments read for them.
  const projectDims = axesFor("task", project?.dimensions ?? []);
  // On a project switch, drop back to that project's default view (`project.view`). AppShell does not key
  // BoardScreen by projectId and so never remounts it, which means the useState initialiser does not re-run on a
  // switch — sync it here. The dep is projectId alone, so switching views inside one project does not fire it.
  useEffect(() => {
    const v = dataAdapter.getProject(projectId)?.view;
    if (v) setView(v);
  }, [projectId]);
  const dimIdsKey = projectDims.map((d) => d.id).join(",");
  // The assignments of every user-defined dimension (taskId→dimId→valueId), read for the whole board in one
  // go, because both the filter chips and the cards' own chips reach every axis. It goes through the query
  // cache rather than a bare effect because a value assigned elsewhere — the detail pane's selects, the CLI
  // — acks with the "tasks" scope, and that is what brings the answer back; an effect keyed on the set of
  // axes would never hear about it, leaving the cards drawing the classification the board had at mount.
  const filterDimAssign = useQuery<DimAssignments>(
    ["dimAssign", projectId, dimIdsKey],
    async () => {
      const results = await Promise.all(
        projectDims.map((d) =>
          fetchProjectDimensionAssignments(projectId, d.id).then((rows) => ({ dimId: d.id, rows })),
        ),
      );
      const m: DimAssignments = {};
      for (const { dimId, rows } of results) {
        // One row per value, so an axis admitting several arrives as several rows for the one task
        // (`AMB-D-826`) — collected into the list the axis's entry holds, rather than the last one winning.
        for (const r of rows) ((m[r.taskId] ??= {})[dimId] ??= []).push(r.valueId);
      }
      return m;
    },
  ).data ?? NO_ASSIGNMENTS;
  // What each card draws of its classification (the rule itself is `cardChips`). Memoised, and keyed on
  // identities that only a write moves, so the cards' own memo holds: a fresh array per card per render
  // would re-render every sibling card on a change of selection.
  const chips = useMemo(
    () => cardChips(projectDims, filterDimAssign),
    [projectDims, filterDimAssign],
  );

  const dims = filterDimensions(projectDims, filterDimAssign);
  // How many axes are actually narrowing, counted over the axes that exist: a selection left behind by a
  // deleted dimension narrows nothing and must not be counted as if it did.
  const narrowedAxes = dims.filter((d) => (sel[d.id]?.length ?? 0) > 0).length;
  const tasks = openRead.tasks.filter((t) => passesFilters(t, dims, sel));
  // The closed column's head, read by core with the filter chips written into the query, so the counts
  // it draws are the narrowed ones without the rest being read. Done and rejected are read apart: the
  // rejected have no completion time, and `-completed` would put them first rather than below the done.
  // The status axis is answered here instead of in the query — a column that status narrows away is
  // simply empty.
  const closedFilter = selectionFilter(dims, sel, ["status"]);
  const doneHead = useHeldTaskPage(boarding
    ? { projectId, filter: `status:done ${closedFilter}`.trim(), sort: "-completed", limit: DONE_COLUMN_CAP, ...searched }
    : count);
  const rejectedHead = useHeldTaskPage(boarding
    ? { projectId, filter: `status:rejected ${closedFilter}`.trim(), sort: "order", limit: DONE_COLUMN_CAP, ...searched }
    : count);
  const wanted = (st: Status) => !sel.status?.length || sel.status.includes(st);
  const closed = closedFromHeads(
    wanted("done") ? doneHead : NO_TASKS, wanted("rejected") ? rejectedHead : NO_TASKS, pinnedId,
  );
  // The narrowing as core takes it, for the views that read for themselves.
  const filter = selectionFilter(dims, sel);
  // Whether a filter or a search is on. A task between two others may then be hidden, and a line drawn over what
  // is left would read as though nothing else joined them, so neither the columns nor the list draws any.
  const narrowed = filter !== "" || rawQ !== "";
  // view=list is read a page at a time, in the order core lays it out in (`sort: "list"`): the filter chips, the
  // ids the search found and the pinned task all go to core, and the total comes back beside the rows. The pager
  // resets to the first page when the project, the view, the filters or the search change. While another view is
  // up the read is the count `projectSize` already asks for.
  // These are Hooks, so they have to sit above the early-return guard below: if the open project is deleted
  // and `project` flips defined→undefined, the number of Hooks must stay the same (Rules of Hooks — a
  // violation throws during render and blacks out the screen). dims/tasks above are null-safe through
  // `axesFor("task", project?.dimensions ?? [])`, so they come out empty and reach no JSX before the guard returns the placeholder.
  const listAt = usePageOffset(`${projectId}|${view}|${selectionKey(sel)}|${rawQ}`);
  const listRead = useHeldTaskPage(
    listing
      ? {
          projectId, filter, sort: "list",
          limit: listAt.pageSize, offset: listAt.offset, ...searched,
        }
      : count,
  );
  const listPager = usePageWindow(listAt, listRead.totalMatched);
  // `narrowed` is asked here too: the rows still up from before a search began come with their dependencies.
  const rowLines = listLines(listRead.tasks.map((t) => t.id), narrowed ? [] : listRead.dependencies);
  const rowLinesWidth = linesWidth(rowLines);
  // The one standing notice this board carries (`AMB-D-535`). Every candidate answers for itself whether
  // it has something to say, and the ordering — which of them wins when more than one does — is
  // `pickBoardNotice`'s alone.
  //
  // `linkFolder`: no folder an AI could be started in, so nothing here is reachable from a session
  // (`AMB-D-533`). Asked of the folders and not of the tasks — a project carrying tasks and no folder is
  // exactly the case nothing else on the screen speaks about. Nothing is drawn until the read comes back.
  //
  // `firstLoop`: a project with nothing in it yet gets the first loop instead of empty columns
  // (`AMB-D-414`) — the one push that puts something on it. The question is about the project, not about
  // the view: `projectSize` counts the project narrowed by nothing at all, so a zero is the project itself
  // being empty, where an empty `tasks` may only be the search or the filter chips biting.
  // Outside Tauri there is no folder to open a terminal in, so the browser iteration keeps its bare columns.
  const notice = pickBoardNotice({
    linkFolder: inTauri() && folders.answered && folders.live.length === 0,
    firstLoop: projectSize === 0 && inTauri(),
    agentHookWiring: wiring.waiting.length > 0,
  });
  // Whether the columns give way to the notice, rather than standing under it. They give way only where
  // there is nothing in them and the notice is the whole of what there is to do here — empty columns under
  // a "link a folder" warning is a screen saying nothing twice. A project that holds tasks keeps its board
  // whatever is standing above it: a notice is a band over the work, not a replacement for it.
  const bareBoard = projectSize === 0 && (notice === "linkFolder" || notice === "firstLoop");
  if (!project) return <div className="placeholder">{t("board.notFound")}</div>;
  // One value on one axis, turned on or off. Selecting is what composes the question (`AMB-D-655`), so
  // nothing here is exclusive: the values pile up within the axis, and an axis left empty narrows nothing.
  const toggleValue = (id: string, value: string) => setSel((prev) => {
    const chosen = prev[id] ?? [];
    return { ...prev, [id]: chosen.includes(value) ? chosen.filter((v) => v !== value) : [...chosen, value] };
  });

  // The project header (toolbar). It is portalled into AppShell's full-width header row so that it spans main
  // plus the right pane — the right pane begins below it. Not drawn for the first instant, while the slot is unset.
  const toolbar = (
    <div className="board__toolbar">
      <div className="viewtabs">
        {VIEWS.map((v) => (
          <button
            key={v}
            className={`viewtab ${tab === "tasks" && v === view ? "viewtab--active" : ""}`}
            onClick={() => { setTab("tasks"); setView(v); onSelectDecision(null); }}
          >
            {viewLabel(v)}
          </button>
        ))}
      </div>
      <span className="board__sep" aria-hidden="true" />
      <button
        className={`boardtab ${tab === "decisions" ? "boardtab--active" : ""}`}
        onClick={() => setTab("decisions")}
      >
        <Icon name="gavel" /> {t("nav.decisions")}
      </button>
      {/* The project's automations, beside its decisions — not a tab of this screen but the way to
          the sidebar's automations with this project picked, since that one screen is the only one
          they have (`AMB-D-992`, `app/src/screens/AutomationsScreen.tsx`). */}
      <button className="boardtab" onClick={onOpenAutomations}>
        <Icon name="rocket" /> {t("auto.title")}
      </button>
      <div className="topbar__spacer" />
      {/* The one control the filters have while they are closed, so it says how many axes are narrowing:
          a filter still in force with its values out of sight looks like tasks that are simply gone. It
          stands with the tasks it acts on — the decisions tab has filters of its own. */}
      {tab === "tasks" && !bareBoard && (
        <button
          className={`filtertoggle ${filtersOpen ? "filtertoggle--active" : ""}`}
          aria-expanded={filtersOpen}
          onClick={() => setFiltersOpen((open) => !open)}
        >
          <Icon name="search" /> {t("board.filters")}
          {narrowedAxes > 0 && <span className="filtertoggle__count">{narrowedAxes}</span>}
        </button>
      )}
      <button className="btn" title={t("projset.title")} aria-label={t("projset.title")} onClick={onOpenSettings}>
        <Icon name="gear" />
      </button>
    </div>
  );

  return (
    <>
      {headerSlot && createPortal(toolbar, headerSlot)}

      {/* Above both tabs, because a notice is about the project and not about what is being looked at in
          it. At most one of them is here, and the one that is won the ordering (`AMB-D-535`); what it
          beat is not lost with it — project settings lists every folder still waiting to be wired. */}
      {notice === "linkFolder" && <LinkFolderNotice onLinkFolder={onOpenSettings} />}
      {notice === "agentHookWiring" && <AgentHookWiringRow projectId={projectId} wiring={wiring} />}

      {tab === "decisions" && (
        <DecisionsScreen
          projectId={projectId}
          selectedDecisionId={selectedDecisionId}
          onSelectDecision={onSelectDecision}
        />
      )}
      {/* The loop speaks about a folder, and `linkFolder` standing ahead of it is what guarantees there
          is one to speak about. */}
      {tab === "tasks" && notice === "firstLoop" && folders.live[0] && (
        <div className="board__firstloop">
          <FirstLoop dir={folders.live[0].path} onStart={(where) => onStartTerminal(projectId, where)} />
        </div>
      )}

      {tab === "tasks" && !bareBoard && (
      <>
      <div className="filterbar">
        <input
          {...asTyped}
          className="board__search"
          type="search"
          placeholder={t("board.searchPh")}
          value={search}
          onChange={(e) => setSearch(e.target.value)}
          style={{ width: 180 }}
        />
        {/* A search that could not run narrows nothing, and narrowing nothing looks exactly like a word
            that matched everything. Say which it was, next to the box that asked. */}
        {searchError != null && (
          <ErrorNote tone="quiet">
            {t("board.searchFailed")} — {errText(searchError)}
          </ErrorNote>
        )}
        {view === "board" && (
          <div className="dimbar">
            <AddDimension onAdd={(name) => store.addDimension(projectId, name)} />
            {projectDims.length >= 1 && (
              <button className="filterchip" onClick={() => { setDimMgrFocus(null); setDimMgrOpen(true); }}><Icon name="gear" /> {t("board.manageDimensions")}</button>
            )}
          </div>
        )}
      </div>

      {/* The filters themselves, opened in place under the bar the toggle sits above. One line per axis,
          because a row of values does not fold onto the same line as the next axis's (`AMB-D-654`) —
          and closed, none of it takes room from the tasks. */}
      {filtersOpen && (
        <div className="filterpanel">
          {dims.map((d) => (
            <div key={d.id} className="filterpanel__axis">
              <span className="faint filterpanel__label">{d.label()}</span>
              <div className="filterpanel__values">
                {/* Each value is a switch: what a reader composes here is the set to narrow to (`AMB-D-655`). */}
                {d.options.map((o) => {
                  const on = sel[d.id]?.includes(o.value) ?? false;
                  return (
                    <button
                      key={o.value}
                      className={`filterchip ${on ? "filterchip--on" : ""}`}
                      aria-pressed={on}
                      onClick={() => toggleValue(d.id, o.value)}
                    >
                      {o.label()}
                    </button>
                  );
                })}
              </div>
            </div>
          ))}
        </div>
      )}

      {view === "board" && (
        <div className="board" ref={boardRef}>
          {STATUS_COLUMNS.map((st) => {
            // The done column is the *closed* column: a rejection folds in here rather than growing a
            // fifth one (`AMB-D-397`). It keeps the "done" heading and count — a rejected task is not an
            // achievement and must not be counted as one — and says how many rejected ride along beside it.
            const isDone = st === "done";
            // Newest completion first, the rejected below the done (`closed`, above). The todo column is read
            // top-down as "what to take next", so there what is ready rises above what is still waiting on a
            // premise. Unless the board is narrowed, every column but the closed one then draws the tasks that wait
            // on each other together.
            const colTasks = isDone ? closed.cards : tasks.filter((t) => t.status === st);
            const ranked = st === "todo" ? colTasks.slice().sort(byReadyFirst) : colTasks;
            const { cards, links } = isDone || narrowed ? { cards: ranked, links: NO_LINKS } : chainColumn(ranked);
            const closedTotal = closed.done + closed.rejected;
            const overflow = isDone && closedTotal > DONE_COLUMN_CAP
              ? {
                  total: closedTotal,
                  // The list narrowed to what this column holds — both terminals, selected together, as
                  // the CLI would ask for them (`status:done,rejected`).
                  onSeeAll: () => { setSel((s) => ({ ...s, status: ["done", "rejected"] })); setView("list"); },
                }
              : undefined;
            return (
              <Column
                key={st}
                name={statusLabel(st)}
                cards={cards}
                links={links}
                chips={chips}
                count={isDone ? closed.done : undefined}
                note={isDone && closed.rejected > 0 ? tf("board.rejectedCount", { n: closed.rejected }) : undefined}
                overflow={overflow}
                selectedTaskId={selectedTaskId}
                onSelectTask={onSelectTask}
                onStatus={setStatusAnimated}
                onSeeAllList={() => setView("list")}
                // Only the todo column offers "add". The plus in the column head composes in the right pane and
                // adds the task directly under the project (a dimension value is assigned later, from the detail).
                onAdd={st === "todo"
                  ? () => onComposeTask({ projectId, label: project.name })
                  : undefined}
                dropKey={st}
                over={drag.overColumn === st}
                draggingId={drag.draggingId}
                homeOf={statusHome}
                canGrab={movableStatus}
                onPress={drag.press}
              />
            );
          })}
        </div>
      )}

      {view === "list" && (
        <>
          <div className="list" style={{ "--lines-w": `${rowLinesWidth}px` } as CSSProperties}>
            {/* The row is a div, not a button: it carries the status control, and a select may not nest inside a button. */}
            {listRead.tasks.map((t, row) => (
              <div key={t.id} className={`row row--lined ${t.id === selectedTaskId ? "row--selected" : ""}`} onClick={() => onSelectTask(t.id)} role="button" data-pane-select>
                <ListRowLines task={t} lines={rowLines[row]} width={rowLinesWidth} />
                <span className="row__status"><StatusSelect id={t.id} status={t.status} onStatus={store.setStatus} premiseChange={t.premiseChange} draft={t.draft} /></span>
                <span className={`row__title ${isClosed(t.status) ? "row__title--closed" : ""}`}>{t.title}</span>
                <span className="row__spacer" />
                {rowLines[row].hidden > 0 && (
                  <span className="meta row__morelines">{tf("board.moreLines", { n: rowLines[row].hidden })}</span>
                )}
                <BlockedChips task={t} />
                <PremiseChangedChip task={t} />
                <TaskRoleChip projectId={t.projectId} roleId={t.roleId} />
                {t.assignee && <FacetAvatar actor={t.assignee} />}
                <PriorityDot priority={t.priority} />
                <DueChip due={t.due} />
                <TaskIdChip id={t.id} />
              </div>
            ))}
          </div>
          <Pager {...listPager} />
        </>
      )}

      {view === "calendar" && (
        <CalendarView
          projectId={projectId}
          filter={filter}
          {...searched}
          selectedTaskId={selectedTaskId}
          onSelectTask={onSelectTask}
        />
      )}

      {view === "timeline" && (
        <TimelineView
          projectId={projectId}
          filter={filter}
          {...searched}
          search={rawQ}
          selectedTaskId={selectedTaskId}
          onSelectTask={onSelectTask}
        />
      )}
      {dimMgrOpen && (
        <DimensionManager
          projectId={projectId}
          focusDimensionId={dimMgrFocus}
          onClose={() => setDimMgrOpen(false)}
          // A value that would not close for its unfinished tasks (`AMB-D-990`): the board narrows to
          // exactly those — the value, and every status that is not finished — the filter core's refusal names.
          onShowUnfinished={(dimensionId, valueId) => {
            setDimMgrOpen(false);
            setTab("tasks");
            setSel({ [`dim:${dimensionId}`]: [String(valueId)], status: ["todo", "in_progress", "blocked"] });
            setFiltersOpen(true);
          }}
        />
      )}
      </>
      )}
      {finishing !== null && (
        <CloseTaskModal
          id={finishing}
          status="done"
          onCancel={() => setFinishing(null)}
          onClose={(report) => { setFinishing(null); moveOnce(finishing, () => store.setStatus(finishing, "done", report)); }}
        />
      )}
    </>
  );
}

/** The affordance for creating a dimension. It appears as a compact chip on the board's dimension row. */
function AddDimension({ onAdd }: { onAdd: (name: string) => void }) {
  const [adding, setAdding] = useState(false);
  const [text, setText] = useState("");
  const commit = () => { if (text.trim()) { onAdd(text.trim()); setText(""); } };
  return adding ? (
    <input
      {...asTyped}
      className="column__addinput"
      autoFocus
      value={text}
      placeholder={t("board.dimensionNamePh")}
      onChange={(e) => setText(e.target.value)}
      onKeyDown={(e) => { if (isEnterSubmit(e)) { commit(); setAdding(false); } if (e.key === "Escape") setAdding(false); }}
      onBlur={() => { commit(); setAdding(false); }}
    />
  ) : (
    <button className="filterchip" onClick={() => setAdding(true)}><Icon name="plus" /> {t("board.addDimension")}</button>
  );
}

// The column is memoised as well. Its cards are memoised in turn, so re-rendering a column does not re-render
// the cards whose props are unchanged. The column itself usually does re-render (the card array and the drop
// handlers are fresh each render); what matters is that a change of selection stops before the sibling cards.
const Column = memo(function Column({
  name, cards, links, chips, count, note, overflow, onSeeAllList, selectedTaskId, onSelectTask, onStatus, onAdd,
  dropKey, over, draggingId, homeOf, canGrab, onPress,
}: {
  name: string;
  cards: TaskCard[];
  /**
   * How each card is joined to its neighbours, by task id (see `chainColumn`). Taken over the whole column,
   * so a chain cut by the cap still runs down from the last card shown.
   */
  links: ReadonlyMap<number, ChainLink>;
  /**
   * The classification each card draws, by task id (see `cardChips`). One map for the whole board, so the
   * per-card arrays keep their identity and the cards' memo survives a re-render of the column.
   */
  chips: Record<string, CardChip[]>;
  /**
   * What the head counts, where that is not simply what the column holds. The closed column needs it:
   * it holds both terminals, and the figure under a "done" heading must count only the done.
   */
  count?: number;
  /** A muted figure beside the count, for what the column holds and the count deliberately leaves out. */
  note?: string;
  /** The done column past its cap: the true total, and the "see closed in list" affordance. */
  overflow?: { total: number; onSeeAll: () => void };
  // Where a non-done column past its cap sends the overflow (a switch to list view). Columns without it are uncapped.
  onSeeAllList?: () => void;
  selectedTaskId: number | null;
  onSelectTask: (id: number) => void;
  onStatus: (id: number, status: Status, reason?: string) => void;
  onAdd?: () => void;
  /**
   * What this column answers to when a card is let go over it. A column with no key takes no cards —
   * it is the whole of what "droppable" used to say, and it is also what a card carries as the column
   * it came from (`./boardDrag`).
   */
  dropKey?: string;
  /** Whether a held card is over this column. The board says so: it is the one place that knows. */
  over?: boolean;
  draggingId?: number | null;
  /**
   * Where a card already is, spelled as a column key.
   *
   * **Not the column it is drawn in.** The done column draws both terminals (`AMB-D-397`), so a
   * rejected card sits under a "done" heading while its own place is `rejected` — and letting it go
   * there is a reader saying it was done after all. Asking the card rather than the column is what
   * keeps that meaning.
   */
  homeOf?: (card: TaskCard) => string;
  /**
   * Which cards may be grabbed, where the answer is not "all of them". A drop writes status, and a task
   * still being created has none to write (`AMB-D-846`), so the card is left where it is rather than
   * dragged into a refusal.
   */
  canGrab?: (card: TaskCard) => boolean;
  onPress?: (id: number, from: string, event: PointerEvent<HTMLElement>) => void;
}) {
  // Capping: for the done column the caller has already trimmed to N and passed `overflow`. Any other column is
  // trimmed to its first N only when it exceeds BOARD_COLUMN_CAP and has somewhere to send the rest (onSeeAllList).
  const capped = !overflow && !!onSeeAllList && cards.length > BOARD_COLUMN_CAP;
  const shownCards = capped ? cards.slice(0, BOARD_COLUMN_CAP) : cards;
  const hiddenCount = capped ? cards.length - BOARD_COLUMN_CAP : 0;
  return (
    <div
      className={`column ${dropKey ? "column--droppable" : ""} ${over ? "column--dragover" : ""}`.trim()}
      // What is under the pointer is read off the document rather than out of the React tree: the
      // gesture is given a point and nothing else (`./boardDrag`).
      {...(dropKey ? { [DROP_ATTR]: dropKey } : {})}
    >
      <div className="column__head">
        <span className="column__name">{name}</span>
        <span className="column__count">{count ?? (overflow ? overflow.total : cards.length)}</span>
        {note && <span className="column__note">{note}</span>}
        {onAdd && (
          <button className="column__addbtn" title={t("card.addTaskTip")} onClick={onAdd}><Icon name="plus" /></button>
        )}
      </div>
      {shownCards.map((t) => {
        const link = links.get(Number(t.id));
        return (
          // The line and the dot are drawn on this box and not on the card, which clips what leaves its own
          // edge (`content-visibility`). Every card has the box, so joining a chain does not remount it.
          <div key={t.id} className={link ? `chain chain--${link}` : "chain"}>
            {link && <span className={`chain__dot chain__dot--${chainStep(t)}`} aria-hidden="true" />}
            <TaskCardView
              task={t}
              chips={chips[t.id]}
              selected={t.id === selectedTaskId}
              home={homeOf?.(t)}
              canGrab={canGrab?.(t) ?? true}
              dragging={t.id === draggingId}
              onPress={onPress}
              onSelect={onSelectTask}
              onStatus={onStatus}
            />
          </div>
        );
      })}
      {overflow ? (
        <button className="column__seeall" onClick={overflow.onSeeAll}>
          {tf("board.seeClosedInList", { n: overflow.total })}
        </button>
      ) : hiddenCount > 0 ? (
        <button className="column__seeall" onClick={onSeeAllList}>
          {tf("board.seeMoreInList", { n: hiddenCount })}
        </button>
      ) : null}
    </div>
  );
});

// Cards are memoised so that a change of selection does not re-render the siblings. For the memo to hold, the
// click props have to be stable references (onSelect=AppShell, onStatus=store, onPress=the gesture's own, which
// holds what to do with a landed card in a ref for exactly this reason) and the id is bound inside the card from
// task.id. The status select in the footer must stop the press to suppress the card's drag start, or selecting
// and dragging cannot both work.
const TaskCardView = memo(function TaskCardView({
  task, chips, selected, home, canGrab = true, dragging, onPress, onSelect, onStatus,
}: {
  task: TaskCard;
  /** The values this task carries on the axes flagged for the card. Undefined when it carries none. */
  chips?: CardChip[];
  selected: boolean;
  /** Where this card already is, which is what says a drop back onto it changes nothing (see `Column`). */
  home?: string;
  /** Whether this one may be grabbed at all (see `Column`'s `canGrab`). */
  canGrab?: boolean;
  dragging?: boolean;
  onPress?: (id: number, from: string, event: PointerEvent<HTMLElement>) => void;
  onSelect: (id: number) => void;
  onStatus: (id: number, status: Status, reason?: string) => void;
}) {
  const grabbable = onPress !== undefined && home !== undefined && canGrab;
  return (
    <div
      className={[
        "card",
        selected ? "card--selected" : "",
        // Struck through once it has ended, either way it ended. Which terminal it reached is the
        // pull-down's to say (it sits in the footer, set to `done` or `rejected`).
        isClosed(task.status) ? "card--closed" : "",
        grabbable ? "card--draggable" : "",
        dragging ? "card--dragging" : "",
      ].join(" ")}
      // The move flourish keys on this to track a card across columns; the flag omits it when off.
      data-flip-id={BOARD_FLIP ? task.id : undefined}
      onPointerDown={grabbable ? (e) => onPress(task.id, home, e) : undefined}
      onClick={() => onSelect(task.id)}
      role="button"
      data-pane-select
    >
      <div className="card__title">{task.title}</div>

      <div className="card__row">
        {task.assignee && (
          <span className="card__assign" title={t("card.assigneeTip")}>
            {t("card.assignee")} <FacetAvatar actor={task.assignee} showName />
          </span>
        )}
        <TaskRoleChip projectId={task.projectId} roleId={task.roleId} />
      </div>

      <div className="card__row">
        <PriorityDot priority={task.priority} />
        <DueChip due={task.due} />
        <BlockedChips task={task} />
        <PremiseChangedChip task={task} />
      </div>

      {/* Its own row rather than more chips on the one above: what the task *is* reads apart from what is
          wrong with it. Drawn only when there is something to draw, so a card on a board with no flagged
          axis keeps exactly the shape it had. The axis is named in the tooltip — on the card the value
          alone is the fact, and spelling out "axis: value" on every chip spends the density `AMB-D-40`
          set out to protect. */}
      {chips && chips.length > 0 && (
        <div className="card__row">
          {chips.map((c) => (
            <span key={c.valueId} className="chip chip--dim" title={`${c.axis}: ${c.value}`}>{c.value}</span>
          ))}
        </div>
      )}

      <div className="card__footer">
        {task.comments > 0 && <span><Icon name="comment" /> {task.comments}</span>}
        <TaskIdChip id={task.id} />
        <span className="card__spacer" />
        <StatusSelect id={task.id} status={task.status} onStatus={onStatus} premiseChange={task.premiseChange} draft={task.draft} />
      </div>
    </div>
  );
});
