// THE WIRING SEAM (paged read side).
//
// Views never hold every task in React state; they come through here for **just the window they show**
// (bounded memory). Inside Tauri that means invoking core's `task_page` (indexed SQLite projection +
// LIMIT/OFFSET), `board_page` (the first cards of the board's open columns) and `tasks_by_ids` (hydrating a set
// of ids); outside Tauri (`npm run dev` in a browser) the mock fixtures are filtered with a subset of the same
// grammar.
//
// Refetching is invalidation-driven, and invalidation is explicit. Our own writes touch only the keys the
// WriteAck names via its scope/affected ids (mutations.applyAck); an external write (`store-changed`) touches
// only the keys reached by folding the rows the **change feed** names into scopes
// (snapshot.readStoreChange→changes.drainChanges→query.invalidateScopes); read-receipt changes refetch coarsely
// (store.markSeen). That keeps "another process's write shows up in the view" without ever copying the whole
// store, and stops every write from refetching every view.
import { useRef } from "react";
import { getSnapshot, inTauri, type Decision } from "./snapshot";
import { useQuery, type QueryKey } from "./query";
import { invoke } from "./ipc";
import { decisionRef, parseRef, taskRef } from "./idref";
import { addDays, compareDue, scheduleDay } from "./calendar";
import { DUE_OVERDUE, DUE_TODAY, DUE_TOMORROW, DUE_WINDOWS, type DueCounts } from "./due";
import { isClosed } from "./status";
import type { Schedule, TaskCard } from "../mock/types";
import type { ArchivedProjectDto, AttachmentDto, BoardColumnDto, BoardPageDto, DecisionCommentDto, InboxPageDto, InboxStandingDto, MadeInDto, SearchHitDto, SearchResultDto, TaskCommitDto, TaskDependenciesDto, TaskDueDayDto, TaskDueSpanDto, TaskPageDto, TaskDependencyEndsDto, DecisionOrderDto, DecisionPageDto, DecisionStateDto, RefTargetDto } from "../bindings/bindings";

// "Today" for the browser mock only. On the Tauri path core's today() resolves due:today, so this is unused.
const TODAY = "2026-06-21";

// The most tasks the due view pulls for one of its windows.
const SUPERSET_CAP = 500;

export interface TaskPageQuery {
  projectId?: number | null;
  filter?: string;
  /** `list` is the order of the board's list view. It needs a project, and comes 50 tasks to the page. */
  sort?: string;
  limit?: number | null;
  offset?: number;
  /** Only these tasks, on top of the filter: what a word search found. `null` narrows nothing; `[]` matches nothing. */
  ids?: readonly number[] | null;
  /** The task named by its number: let in beside `ids` and put first. The filter holds it like any other task. */
  pin?: number | null;
}

export interface TaskPage {
  tasks: TaskCard[];
  totalMatched: number;
  /** What joins the page's tasks, for the `list` sort with nothing narrowing it; empty for any other read. */
  dependencies: TaskDependencyEndsDto[];
}

/** The page with no task on it. */
export const NO_TASKS: TaskPage = { tasks: [], totalMatched: 0, dependencies: [] };

/** Fetch one page of tasks (Tauri: `task_page`; browser: mock fixtures filtered with the same grammar). */
export async function fetchTaskPage(q: TaskPageQuery): Promise<TaskPage> {
  if (inTauri()) {
    const r = await invoke<TaskPageDto>("task_page", {
      projectId: q.projectId ?? null,
      filter: q.filter ?? "",
      sort: q.sort ?? "order",
      limit: q.limit ?? null,
      offset: q.offset ?? 0,
      ids: q.ids ?? null,
      pin: q.pin ?? null,
    });
    return { tasks: r.tasks, totalMatched: r.totalMatched, dependencies: r.dependencies };
  }
  return mockTaskPage(q);
}

/** Hydrate a set of ids into TaskCards (Tauri: `tasks_by_ids`; browser: from fixtures). Input order is kept. */
export async function fetchTasksByIds(ids: number[]): Promise<TaskCard[]> {
  if (ids.length === 0) return [];
  if (inTauri()) {
    return invoke<TaskCard[]>("tasks_by_ids", { ids });
  }
  const map = new Map(getSnapshot().tasks.map((t) => [t.id, t]));
  return ids.map((id) => map.get(id)).filter((t): t is TaskCard => !!t);
}

/** The cache key of a paged query. `ids` rides as text, where "no ids given" (`null`) and "none found" (`""`) stay apart. */
function taskPageKey(q: TaskPageQuery): QueryKey {
  return [
    "taskPage", q.projectId ?? null, q.filter ?? "", q.sort ?? "order", q.limit ?? null, q.offset ?? 0,
    q.ids?.join(",") ?? null, q.pin ?? null,
  ];
}

/** Subscribing hook around a paged query (refetches when the query, the page, or the data changes). */
export function useTaskPage(q: TaskPageQuery): TaskPage & { loading: boolean } {
  const { data, loading } = useQuery<TaskPage>(taskPageKey(q), () => fetchTaskPage(q));
  return { ...(data ?? NO_TASKS), loading };
}

/**
 * {@link useTaskPage} for a view turned page by page, and for a board being searched: the last answer stands
 * until the next one arrives, so neither the rows nor the pager blink out between two reads. It stands only
 * within one project and one page size — another project's rows are not an answer about this one, and neither is
 * a count read with `limit: 0`. A read that failed holds nothing either: the rows of an earlier query would pass
 * for its answer.
 */
export function useHeldTaskPage(q: TaskPageQuery): TaskPage {
  const { data, error } = useQuery<TaskPage>(taskPageKey(q), () => fetchTaskPage(q));
  const scope = `${q.projectId ?? ""}|${q.limit ?? ""}`;
  const held = useRef<{ scope: string; page: TaskPage } | null>(null);
  if (data) held.current = { scope, page: data };
  else if (error !== undefined || held.current?.scope !== scope) held.current = null;
  return held.current?.page ?? NO_TASKS;
}

/** What the board's open columns are read for. The filter is only what the reader chose: anything in it narrows. */
export type BoardPageQuery = { projectId: number } & Pick<TaskPageQuery, "filter" | "ids" | "pin">;

const NO_CARDS: BoardColumnDto = { tasks: [], total: 0, dependencies: [] };
/** The open columns with no task in them. */
const NO_BOARD: BoardPageDto = { todo: NO_CARDS, inProgress: NO_CARDS, blocked: NO_CARDS };
/** How many cards of a column the browser mock gives, as core does. */
const MOCK_COLUMN_FIRST = 50;

/** Fetch the first cards of each open column, with the column's total (Tauri: `board_page`; browser: from fixtures). */
export async function fetchBoardPage(q: BoardPageQuery): Promise<BoardPageDto> {
  if (inTauri()) {
    return invoke<BoardPageDto>("board_page", {
      projectId: q.projectId, filter: q.filter ?? "", ids: q.ids ?? null, pin: q.pin ?? null,
    });
  }
  const matched = mockTaskPage(q).tasks;
  const column = (status: TaskCard["status"]): BoardColumnDto => {
    const tasks = matched.filter((t) => t.status === status);
    return { tasks: tasks.slice(0, MOCK_COLUMN_FIRST), total: tasks.length, dependencies: [] };
  };
  return { todo: column("todo"), inProgress: column("in_progress"), blocked: column("blocked") };
}

/**
 * Subscribing hook around {@link fetchBoardPage}. The last answer stands until the next one, within one project,
 * as {@link useHeldTaskPage}'s does. `null` is a board that is not up: nothing is asked, and nothing held.
 */
export function useHeldBoardPage(q: BoardPageQuery | null): BoardPageDto {
  const { data, error } = useQuery<BoardPageDto>(
    ["boardPage", q?.projectId ?? null, q?.filter ?? "", q?.ids?.join(",") ?? null, q?.pin ?? null],
    () => (q ? fetchBoardPage(q) : Promise.resolve(NO_BOARD)),
  );
  const scope = q?.projectId ?? null;
  const held = useRef<{ scope: number | null; page: BoardPageDto } | null>(null);
  if (data) held.current = { scope, page: data };
  else if (error !== undefined || held.current?.scope !== scope) held.current = null;
  return held.current?.page ?? NO_BOARD;
}

/** Fetch the days the matching tasks are due between, whatever page is up. `null` when none has a due. */
async function fetchTaskDueSpan(q: Pick<TaskPageQuery, "projectId" | "filter" | "ids">): Promise<TaskDueSpanDto | null> {
  if (inTauri()) {
    return invoke<TaskDueSpanDto | null>("task_due_span", {
      projectId: q.projectId ?? null, filter: q.filter ?? "", ids: q.ids ?? null,
    });
  }
  const days = mockTaskPage(q).tasks.flatMap((t) => (t.due ? [scheduleDay(t.due)] : [])).sort();
  return days.length > 0 ? { first: days[0], last: days[days.length - 1] } : null;
}

/**
 * Subscribing hook around {@link fetchTaskDueSpan}. `undefined` until the first answer arrives; from then on the
 * last answer stands until the next one, within one project, as {@link useHeldTaskPage}'s does.
 */
export function useHeldTaskDueSpan(
  q: Pick<TaskPageQuery, "projectId" | "filter" | "ids">,
): TaskDueSpanDto | null | undefined {
  const { data, error } = useQuery<TaskDueSpanDto | null>(
    ["taskDueSpan", q.projectId ?? null, q.filter ?? "", q.ids?.join(",") ?? null],
    () => fetchTaskDueSpan(q),
  );
  const scope = q.projectId ?? null;
  const held = useRef<{ scope: number | null; span: TaskDueSpanDto | null } | null>(null);
  if (data !== undefined) held.current = { scope, span: data };
  else if (error !== undefined || held.current?.scope !== scope) held.current = null;
  return held.current?.span;
}

/** The tasks due on the days from `from` to `to` (`YYYY-MM-DD`), both ends included, narrowed as a page is. */
export interface TaskDueDaysQuery extends Pick<TaskPageQuery, "projectId" | "filter" | "ids" | "pin"> {
  from: string;
  to: string;
}

const NO_DAYS: TaskDueDayDto[] = [];
/** How many tasks of a day the browser mock names, as core does. */
const MOCK_DAY_FIRST = 3;

/** Fetch each day's total and first tasks, in list order. A day with no task is not among the answers. */
export async function fetchTaskDueDays(q: TaskDueDaysQuery): Promise<TaskDueDayDto[]> {
  if (inTauri()) {
    return invoke<TaskDueDayDto[]>("task_due_days", {
      projectId: q.projectId ?? null, filter: q.filter ?? "", from: q.from, to: q.to,
      ids: q.ids ?? null, pin: q.pin ?? null,
    });
  }
  const { from, to, ...narrowing } = q;
  const days = new Map<string, TaskCard[]>();
  for (const task of mockTaskPage(narrowing).tasks) {
    const day = task.due && scheduleDay(task.due);
    if (!day || day < from || to < day) continue;
    days.set(day, [...(days.get(day) ?? []), task]);
  }
  return [...days.keys()].sort().map((day) => {
    const due = days.get(day)!;
    return { day, total: due.length, first: due.slice(0, MOCK_DAY_FIRST) };
  });
}

/**
 * Subscribing hook around {@link fetchTaskDueDays}. The last answer stands until the next one, within one
 * project, as {@link useHeldTaskPage}'s does: each day is named, so a month turned away from cannot land on a
 * wrong one.
 */
export function useHeldTaskDueDays(q: TaskDueDaysQuery): TaskDueDayDto[] {
  const { data, error } = useQuery<TaskDueDayDto[]>(
    ["taskDueDays", q.projectId ?? null, q.filter ?? "", q.from, q.to, q.ids?.join(",") ?? null, q.pin ?? null],
    () => fetchTaskDueDays(q),
  );
  const scope = q.projectId ?? null;
  const held = useRef<{ scope: number | null; days: TaskDueDayDto[] } | null>(null);
  if (data) held.current = { scope, days: data };
  else if (error !== undefined || held.current?.scope !== scope) held.current = null;
  return held.current?.days ?? NO_DAYS;
}

/**
 * The counts behind the sidebar's due row (`core/due`): what wants a hand now, and what is coming
 * tomorrow. Three counting queries — `limit: 0` asks the store for the total and for no rows at all —
 * so a badge that is usually zero costs no task cards. They ride the same `taskPage` keys as any list,
 * so a write that moves a due date refetches them without a path of their own.
 *
 * The day the store compares against is its own, resolved per query; a window left open across midnight
 * therefore holds yesterday's counts until the next write or refocus, the same way a due chip already
 * holds the day it was drawn on.
 */
export function useDueCounts(): DueCounts {
  const overdue = useTaskPage({ filter: DUE_OVERDUE, limit: 0 });
  const today = useTaskPage({ filter: DUE_TODAY, limit: 0 });
  const tomorrow = useTaskPage({ filter: DUE_TOMORROW, limit: 0 });
  return { stop: overdue.totalMatched + today.totalMatched, heed: tomorrow.totalMatched };
}

/** One row of the "archived" section at the bottom of the sidebar. */
export type ArchivedProject = ArchivedProjectDto;

/**
 * Fetch the archived projects. They are absent from snapshot's `projects` (= `project_overview` = active only),
 * so they need their own read path, `project_list_archived`. Most-recently-updated first, ties broken by id.
 * The browser iteration loop (`npm run dev`) has no archived projects, hence the empty array.
 */
export async function fetchArchivedProjects(): Promise<ArchivedProject[]> {
  if (inTauri()) return invoke<ArchivedProjectDto[]>("project_list_archived", {});
  return [];
}

/**
 * Subscribing read of the archived projects (the collapsible sidebar section). Archiving, unarchiving, deleting
 * and renaming a project all return a WriteAck scoped to `tasks` (commands.rs), so `applyAck` invalidates this
 * key and it refetches.
 */
export function useArchivedProjects(): ArchivedProject[] {
  const { data } = useQuery<ArchivedProject[]>(["archivedProjects"], fetchArchivedProjects);
  return data ?? [];
}

/** One page of a project's decisions, as core is asked for it. */
export interface DecisionPageQuery {
  projectId: number;
  filter?: string;
  /** Only the decisions in any of these states, on top of the filter. Empty narrows nothing. */
  states?: readonly DecisionStateDto[];
  order?: DecisionOrderDto;
  limit?: number | null;
  offset?: number;
  /** Only these decisions, on top of the rest: what a word search found. `null` narrows nothing; `[]` matches nothing. */
  ids?: readonly number[] | null;
  /** The decision named by its number: let in beside `ids` and put first. The filter and the states hold it like any other. */
  pin?: number | null;
}

export interface DecisionPage {
  decisions: Decision[];
  totalMatched: number;
}

const NO_DECISIONS: DecisionPage = { decisions: [], totalMatched: 0 };

/** Fetch one page of a project's decisions (Tauri: `decision_page`; browser: the snapshot's, narrowed the same way). */
export async function fetchDecisionPage(q: DecisionPageQuery): Promise<DecisionPage> {
  if (inTauri()) {
    const r = await invoke<DecisionPageDto>("decision_page", {
      projectId: q.projectId,
      filter: q.filter ?? "",
      states: q.states ?? [],
      ids: q.ids ?? null,
      pin: q.pin ?? null,
      order: q.order ?? "createdDesc",
      limit: q.limit ?? null,
      offset: q.offset ?? 0,
    });
    return { decisions: r.decisions, totalMatched: r.totalMatched };
  }
  return mockDecisionPage(q);
}

/**
 * Subscribing hook around {@link fetchDecisionPage}, for the decision list. The last answer stands until the next
 * one, within one project and one page size, as {@link useHeldTaskPage}'s does.
 */
export function useHeldDecisionPage(q: DecisionPageQuery): DecisionPage {
  const { data, error } = useQuery<DecisionPage>(
    [
      "decisionPage", q.projectId, q.filter ?? "", q.states?.join(",") ?? "", q.order ?? "createdDesc",
      q.limit ?? null, q.offset ?? 0, q.ids?.join(",") ?? null, q.pin ?? null,
    ],
    () => fetchDecisionPage(q),
  );
  const scope = `${q.projectId}|${q.limit ?? ""}`;
  const held = useRef<{ scope: string; page: DecisionPage } | null>(null);
  if (data) held.current = { scope, page: data };
  else if (error !== undefined || held.current?.scope !== scope) held.current = null;
  return held.current?.page ?? NO_DECISIONS;
}

/**
 * Fetch the decisions an edge can be drawn to from `decisionId` (Tauri: `decision_edge_candidates`; browser: none,
 * the picker being drawn only inside Tauri).
 */
async function fetchDecisionEdgeCandidates(decisionId: number, text: string): Promise<Decision[]> {
  if (inTauri()) return invoke<Decision[]>("decision_edge_candidates", { decisionId, text });
  return [];
}

/**
 * Subscribing read of the decisions an edge can be drawn to from one decision, narrowed by `text`: the newest
 * ones, up to core's cap. The last answer stands until the next one, within one decision. `candidates === null`
 * means no answer yet, which is not the same as "none".
 */
export function useDecisionEdgeCandidates(
  decisionId: number,
  text: string,
): { candidates: Decision[] | null; error: unknown } {
  const q = text.trim();
  const { data, error } = useQuery<Decision[]>(
    ["decisionEdgeCandidates", decisionId, q],
    () => fetchDecisionEdgeCandidates(decisionId, q),
  );
  const held = useRef<{ decisionId: number; candidates: Decision[] } | null>(null);
  if (data) held.current = { decisionId, candidates: data };
  else if (error !== undefined || held.current?.decisionId !== decisionId) held.current = null;
  return { candidates: held.current?.candidates ?? null, error };
}

/**
 * The ids of a project's decisions matching `text` — the search, run by core rather than over the page.
 *
 * The page payload carries a decision's title and body but not its comment thread, so a client-side
 * substring match can only ever reach two of the three places the words reach, and the CLI answers a search
 * the GUI cannot. Loading every thread to close that gap is the opposite of what a bounded page is for, so
 * the query goes to core instead and comes back as ids the list hands to its own read ({@link DecisionPageQuery.ids}).
 *
 * `hits === null` means "no search" (an empty box), which is not the same as "matched nothing" — the caller
 * must not confuse an unasked question with an empty answer.
 *
 * `error` is handed back rather than swallowed. A search that could not run leaves `hits` null, and null is
 * "narrow by nothing", so the screen shows **every** decision — a refusal wearing the face of a word that
 * matched everything. It has to be said out loud, or the next failure here is as quiet as the first was.
 */
export function useDecisionSearchIds(
  projectId: number,
  text: string,
): { hits: Set<number> | null; error: unknown } {
  return useSearchIds("decisionSearch", projectId, text, fetchDecisionSearchIds);
}

/**
 * The ids of a project's tasks matching `text` — the board's search, and the task twin of
 * {@link useDecisionSearchIds}.
 *
 * A card carries no comment body (only the count), no label and no attachment name, so a client-side
 * substring match reaches two of the five faces the word index carries. The typed text therefore goes to
 * `task_search` — the same match the read-model runs — and comes back as ids: the list, the board, the calendar
 * and the timeline hand them to their own reads ({@link TaskPageQuery.ids}). It goes as a term rather than through
 * the page's filter expression: the grammar carries no words at all, and could not carry a phrase if it did —
 * it splits on whitespace, so everything after the first word would be dropped (`AMB-D-449`).
 *
 * The three states, and the error, are exactly {@link useDecisionSearchIds}'s — see there.
 */
export function useTaskSearchIds(
  projectId: number,
  text: string,
): { hits: Set<number> | null; error: unknown } {
  return useSearchIds("taskSearch", projectId, text, fetchTaskSearchIds);
}

/** The one implementation behind both id-narrowing searches. `keyPrefix` keeps the two query caches apart. */
function useSearchIds(
  keyPrefix: string,
  projectId: number,
  text: string,
  fetchIds: (projectId: number, text: string) => Promise<number[] | null>,
): { hits: Set<number> | null; error: unknown } {
  const q = text.trim();
  const { data, error } = useQuery<number[] | null>(
    [keyPrefix, projectId, q],
    () => fetchIds(projectId, q),
  );
  // Hold the last answer while the next one is in flight. Every keystroke is a new query key, so `data` is
  // undefined for a render — and reading that as "no search" makes the list flash back to every row
  // between characters. An empty result is an answer and is kept as one; only "not back yet" falls through.
  const held = useRef<Set<number> | null>(null);
  if (q === "") held.current = null;
  else if (data) held.current = new Set(data);
  return { hits: held.current, error: q === "" ? undefined : error };
}

/** The fetch behind {@link useTaskSearchIds}. `null` for an empty query — nothing to ask. */
async function fetchTaskSearchIds(projectId: number, text: string): Promise<number[] | null> {
  if (text === "") return null;
  if (inTauri()) return invoke<number[]>("task_search", { projectId, text });
  // Browser fallback. The fixtures carry no comment bodies, no labels and no attachments, so title and
  // notes *are* the whole of what could match here — the mock's shape, not a second definition of the
  // search. Several words AND, as they do in core.
  const terms = text.toLowerCase().split(/\s+/).filter(Boolean);
  return getSnapshot()
    .tasks.filter((t) => t.projectId === projectId)
    .filter((t) => {
      const hay = `${t.title}\n${t.notes ?? ""}`.toLowerCase();
      return terms.every((term) => hay.includes(term));
    })
    .map((t) => t.id);
}

/** The fetch behind {@link useDecisionSearchIds}. `null` for an empty query — nothing to ask. */
async function fetchDecisionSearchIds(projectId: number, text: string): Promise<number[] | null> {
  if (text === "") return null;
  if (inTauri()) return invoke<number[]>("decision_search", { projectId, text });
  // Browser fallback. The fixtures carry no decisions and no decision comments at all, so title and body
  // *are* the whole of what could match here — this is the mock's shape, not a second definition of the
  // search.
  const needle = text.toLowerCase();
  return getSnapshot()
    .decisions.filter((d) => d.project?.id === projectId)
    .filter((d) => d.title.toLowerCase().includes(needle) || d.body.toLowerCase().includes(needle))
    .map((d) => d.id);
}

/** Hydrate ids into decisions (Tauri: `decisions_by_ids`; browser: from the snapshot). Input order is kept. */
export async function fetchDecisionsByIds(ids: number[]): Promise<Decision[]> {
  if (ids.length === 0) return [];
  if (inTauri()) {
    return invoke<Decision[]>("decisions_by_ids", { ids });
  }
  const map = new Map(getSnapshot().decisions.map((d) => [d.id, d]));
  return ids.map((id) => map.get(id)).filter((d): d is Decision => !!d);
}

/** Subscribing read of a single decision (so the detail pane need not lean on snapshot.decisions). */
export function useDecision(id: number | null): Decision | undefined {
  const { data } = useQuery<Decision | undefined>(
    ["decision", id],
    () => (id ? fetchDecisionsByIds([id]).then((r) => r[0]) : Promise.resolve(undefined)),
  );
  return data;
}

/** One durable comment on a decision record (generated DTO). */
export type DecisionComment = DecisionCommentDto;

/** Fetch a decision's live comments, oldest first (Tauri: `decision_comments`; browser mock: empty). */
export async function fetchDecisionComments(decisionId: number): Promise<DecisionComment[]> {
  if (inTauri()) return invoke<DecisionCommentDto[]>("decision_comments", { decisionId });
  return [];
}

/**
 * Subscribing read of a decision's comments (the thread in the decision detail pane). Posting one returns a
 * WriteAck (decisions scope + the decision id), which invalidates `["decisionComments", id]` and triggers the
 * refetch (mutations.applyAck).
 */
export function useDecisionComments(decisionId: number | null): DecisionComment[] {
  const { data } = useQuery<DecisionComment[]>(
    ["decisionComments", decisionId],
    () => (decisionId ? fetchDecisionComments(decisionId) : Promise.resolve([])),
  );
  return data ?? [];
}

/** One place the words are written (generated DTO). */
export type SearchHit = SearchHitDto;
/** Which face a hit landed on — a title, a body, a comment, an axis label, an attachment's name. */
export type SearchFace = SearchHitDto["face"];
/** Which record the words are on — one of the two axes (`AMB-D-562`). `null` keeps both sides. */
export type SearchKind = "task" | "decision";

/** How many hits one page of the search screen holds. Core's own default is the same number. */
export const SEARCH_PAGE = 20;

export interface SearchQuery {
  /** The words as typed. Empty means nothing was asked. */
  text: string;
  kind: SearchKind | null;
  /** Which face of the record the words are on — the other axis. `null` keeps every face. */
  face: SearchFace | null;
  /**
   * The grammar of the side `kind` names — `task list`'s for a task, `decision list`'s for a decision
   * (`AMB-D-563`). Empty means no narrowing; a narrowing with no `kind` beside it is refused, there
   * being no vocabulary to read it in.
   */
  filter: string;
  /**
   * The one project to look in, held apart from `filter` rather than written into it (`AMB-D-564`):
   * a project is an axis both sides carry, so naming one inside the expression would take the
   * decisions out of the answer as a side effect. `null` is every project.
   */
  projectId: number | null;
  offset: number;
}

export interface SearchAnswer {
  hits: SearchHit[];
  totalMatched: number;
}

/**
 * Run the cross-cutting search (`AMB-D-449`) — every place the words are written, hit by hit, across
 * tasks, decisions and the comments on either.
 *
 * `null` for an empty box: an unasked question is not an empty answer, and the screen says so differently.
 */
export async function fetchSearch(q: SearchQuery): Promise<SearchAnswer | null> {
  const text = q.text.trim();
  if (text === "") return null;
  if (inTauri()) {
    const r = await invoke<SearchResultDto>("search", {
      text,
      kind: q.kind,
      face: q.face,
      filter: q.filter.trim() || null,
      projectId: q.projectId,
      limit: SEARCH_PAGE,
      offset: q.offset,
    });
    return { hits: r.hits, totalMatched: r.totalMatched };
  }
  return mockSearch(text, q);
}

/**
 * Subscribing read of one page of hits. The error is handed back rather than swallowed: a search that
 * could not run — an unparsable `filter`, above all — must not read as a word that matched nothing.
 */
export function useSearch(q: SearchQuery): { answer: SearchAnswer | null; loading: boolean; error: unknown } {
  const { data, loading, error } = useQuery<SearchAnswer | null>(
    ["search", q.text.trim(), q.kind, q.face, q.filter.trim(), q.projectId, q.offset],
    () => fetchSearch(q),
  );
  return { answer: data ?? null, loading, error };
}

/**
 * The browser fallback (`npm run dev`). The fixtures carry no comments, no dimension labels and no
 * attachments, so title and body *are* the whole of what could match here — the mock's shape, not a
 * second definition of the search. Nothing in a fixture carries the instant a hit would report, so the
 * row shows no time rather than an invented one.
 *
 * The standing is filled from the same fixture the hit came off, down to what a fixture actually holds:
 * the state, the priority and whether a decision is still being written, and no placements, because
 * nothing here is filed on an axis. An empty list is what that is — the absent standing means something
 * else entirely (a record that stopped being readable), and handing one back here would draw a row the
 * Tauri path never draws.
 */
function mockSearch(text: string, q: SearchQuery): SearchAnswer {
  const needles = text.toLowerCase().split(/\s+/).filter(Boolean);
  const has = (s: string) => needles.every((n) => s.toLowerCase().includes(n));
  const hits: SearchHit[] = [];
  const push = (
    kind: "task" | "decision",
    face: SearchFace,
    ref: string,
    title: string,
    body: string,
    standing: SearchHit["standing"],
  ) => {
    if (q.face !== null && q.face !== face) return;
    const source = face === "title" ? title : body;
    if (!has(source)) return;
    const at = source.toLowerCase().indexOf(needles[0] ?? "");
    const snippet = source.slice(Math.max(0, at - 30), at + 90);
    hits.push({
      face,
      kind,
      ref,
      title,
      at: "",
      snippet,
      // Drawn from the same rule this mock already picked the row by — a lowercase substring, with none
      // of the core's folding. That keeps the browser's approximation one thing end to end rather than a
      // highlight disagreeing with the rows around it; the folded answer is the core's, and under Tauri
      // it is the core that answers.
      matches: mockRanges(snippet, needles),
      standing,
    });
  };
  // The scope reaches both sides alike, which is the whole reason it is an argument and not a key of
  // the narrowing expression (`AMB-D-564`).
  const inScope = (projectId: number | null | undefined) =>
    q.projectId === null || projectId === q.projectId;
  if (q.kind !== "decision") {
    for (const t of getSnapshot().tasks) {
      if (!inScope(t.projectId)) continue;
      const standing = { status: t.status, priority: t.priority ?? undefined, draft: false, labels: [] };
      push("task", "title", taskRef(t.id), t.title, t.notes, standing);
      push("task", "body", taskRef(t.id), t.title, t.notes, standing);
    }
  }
  if (q.kind !== "task") {
    for (const d of getSnapshot().decisions) {
      if (!inScope(d.project?.id)) continue;
      const standing = { status: d.status, draft: d.draft, labels: [] };
      push("decision", "title", decisionRef(d.id), d.title, d.body, standing);
      push("decision", "body", decisionRef(d.id), d.title, d.body, standing);
    }
  }
  // Face first, as core orders it; within a face the fixtures carry no instant to break ties by.
  const tier: SearchFace[] = ["title", "body", "comment", "label", "attachment"];
  hits.sort((a, b) => tier.indexOf(a.face) - tier.indexOf(b.face));
  return { hits: hits.slice(q.offset, q.offset + SEARCH_PAGE), totalMatched: hits.length };
}

/**
 * Every place a needle sits in the excerpt, in the shape a hit row reads: character positions, sorted,
 * and merged so no two overlap — two needles landing on the same characters have to arrive as one run,
 * or the row would have to reconcile them.
 *
 * Characters, not code units: the row splits the excerpt with `Array.from`, and positions counted any
 * other way would point at the wrong place the moment a fixture holds one.
 */
function mockRanges(snippet: string, needles: string[]): SearchHit["matches"] {
  const hay = Array.from(snippet).map((c) => c.toLowerCase());
  const found: { start: number; end: number }[] = [];
  for (const raw of needles) {
    const needle = Array.from(raw.toLowerCase());
    if (needle.length === 0) continue;
    for (let i = 0; i + needle.length <= hay.length; i++) {
      if (needle.every((c, k) => hay[i + k] === c)) {
        found.push({ start: i, end: i + needle.length });
        i += needle.length - 1;
      }
    }
  }
  found.sort((a, b) => a.start - b.start || a.end - b.end);
  const merged: { start: number; end: number }[] = [];
  for (const r of found) {
    const last = merged[merged.length - 1];
    if (last && r.start <= last.end) last.end = Math.max(last.end, r.end);
    else merged.push({ ...r });
  }
  return merged;
}

/** Subscribing read of a single task (fetched on its own via `tasks_by_ids`, not taken from snapshot.tasks). */
export function useTask(id: number | null): TaskCard | undefined {
  const { data } = useQuery<TaskCard | undefined>(
    ["task", id],
    () => (id !== null ? fetchTasksByIds([id]).then((r) => r[0]) : Promise.resolve(undefined)),
  );
  return data;
}

/** What an in-body link resolves to (generated DTO). `kind` decides whether the task or decision pane opens. */
export type RefTarget = RefTargetDto;

/**
 * Resolve one conversational reference found in a body (`#NNN` / `T-NN` / `D-NN`) to the id of a real entity.
 * Under Tauri this goes to core's `resolve_ref` (which reuses `resolve_any_ref`); in the browser mock it matches
 * the number against the snapshot. Numbers are **globally unique on this machine**, so no project context is
 * needed and `#NNN` names exactly one entity. Unknown or ambiguous input yields null.
 */
export async function resolveRef(input: string): Promise<RefTarget | null> {
  if (inTauri()) return invoke<RefTarget | null>("resolve_ref", { input });
  return mockResolveRef(input);
}

/** The browser-mock reference resolver: match on fixture id (the id *is* the conversational number), covering the smallest useful subset of core's branches. */
function mockResolveRef(input: string): RefTarget | null {
  const s = input.trim();
  const { tasks, decisions } = getSnapshot();
  const findTask = (n: number): RefTarget | null => {
    const t = tasks.find((x) => x.id === n);
    return t ? { kind: "task", id: t.id } : null;
  };
  const findDecision = (n: number): RefTarget | null => {
    const d = decisions.find((x) => x.id === n);
    return d ? { kind: "decision", id: d.id } : null;
  };
  const typed = parseRef(s);
  if (typed) return typed.space === "task" ? findTask(typed.num) : findDecision(typed.num);
  const num = /^(\d+)$/.exec(s);
  if (num) return findTask(Number(num[1])) ?? findDecision(Number(num[1]));
  return null;
}

/** One attachment (generated DTO). The viewer branches on `mime` and builds the stream URL from `blobHash`. */
export type Attachment = AttachmentDto;

/**
 * What an attachment can hang off. Besides a body (task/decision), an individual comment can carry attachments
 * too (task_comment/decision_comment). Matches the values core's `AttachmentTarget::parse` accepts.
 */
export type AttachTargetType = "task" | "decision" | "task_comment" | "decision_comment";

/** Fetch a target's live attachments in attach order (Tauri: `attachments_for`; browser: empty). */
export async function fetchAttachments(targetType: AttachTargetType, targetId: number): Promise<Attachment[]> {
  if (inTauri()) return invoke<AttachmentDto[]>("attachments_for", { targetType, targetId });
  return [];
}

/** Subscribing read of the attachments (add/remove return a WriteAck that invalidates the target id — applyAck). */
export function useAttachments(targetType: AttachTargetType, targetId: number | null): Attachment[] {
  const { data } = useQuery<Attachment[]>(
    ["attachments", targetType, targetId],
    () => (targetId !== null ? fetchAttachments(targetType, targetId) : Promise.resolve([])),
  );
  return data ?? [];
}

/** One git commit SHA recorded on a task (generated DTO). Amenbo stores it opaque — the AI reads git. */
export type TaskCommit = TaskCommitDto;

/** Fetch a task's recorded commit SHAs, oldest first (Tauri: `task_commits`; browser: empty). */
export async function fetchTaskCommits(taskId: number): Promise<TaskCommit[]> {
  if (inTauri()) return invoke<TaskCommitDto[]>("task_commits", { taskId });
  return [];
}

/** Subscribing read of a task's commit SHAs (add/remove return a WriteAck that invalidates the task id — applyAck). */
export function useTaskCommits(taskId: number | null): TaskCommit[] {
  const { data } = useQuery<TaskCommit[]>(
    ["commits", taskId],
    () => (taskId !== null ? fetchTaskCommits(taskId) : Promise.resolve([])),
  );
  return data ?? [];
}

/** The tasks on both ends of a task's dependencies, ended ones included (generated DTO). */
export type TaskDependencies = TaskDependenciesDto;

/** Fetch both ends of a task's dependencies (Tauri: `task_dependencies`; browser: from fixtures, whose
 *  only record of a dependency is each card's `blockedBy`). */
export async function fetchTaskDependencies(taskId: number): Promise<TaskDependencies> {
  if (inTauri()) return invoke<TaskDependenciesDto>("task_dependencies", { taskId });
  const tasks = getSnapshot().tasks;
  const linked = (t: TaskCard) => ({ id: t.id, name: t.title, ref: taskRef(t.id), status: t.status });
  const waitsOn = tasks.find((t) => t.id === taskId)?.blockedBy.map((b) => b.id) ?? [];
  return {
    blockers: (await fetchTasksByIds(waitsOn)).map(linked),
    dependents: tasks.filter((t) => t.blockedBy.some((b) => b.id === taskId)).map(linked),
  };
}

/** Subscribing read of both ends of a task's dependencies. Any task write refetches it: a row shows the
 *  other task's title and status, so the task that changed is usually not the one it is read for. */
export function useTaskDependencies(taskId: number): TaskDependencies | null {
  const { data } = useQuery<TaskDependencies>(
    ["taskDependencies", taskId],
    () => fetchTaskDependencies(taskId),
  );
  return data ?? null;
}

/** The session a task or a decision was made in (generated DTO) — the pane, and what it was called then. */
export type MadeIn = MadeInDto;

/** Fetch the pane a task was made in (Tauri: `task_made_in`; browser: none). */
export async function fetchTaskMadeIn(taskId: number): Promise<MadeIn | null> {
  if (inTauri()) return invoke<MadeInDto | null>("task_made_in", { taskId });
  return null;
}

/** Fetch the pane a decision was made in (Tauri: `decision_made_in`; browser: none). */
export async function fetchDecisionMadeIn(decisionId: number): Promise<MadeIn | null> {
  if (inTauri()) return invoke<MadeInDto | null>("decision_made_in", { decisionId });
  return null;
}

/**
 * Subscribing read of the pane a task was made in.
 *
 * It is written once, in the same transaction as the task, and never again — so nothing invalidates
 * it and the row is drawn from the first read for as long as the pane is open.
 */
export function useTaskMadeIn(taskId: number | null): MadeIn | null {
  const { data } = useQuery<MadeIn | null>(
    ["madeIn", "task", taskId],
    () => (taskId !== null ? fetchTaskMadeIn(taskId) : Promise.resolve(null)),
  );
  return data ?? null;
}

/** The decision's side of {@link useTaskMadeIn}. */
export function useDecisionMadeIn(decisionId: number | null): MadeIn | null {
  const { data } = useQuery<MadeIn | null>(
    ["madeIn", "decision", decisionId],
    () => (decisionId !== null ? fetchDecisionMadeIn(decisionId) : Promise.resolve(null)),
  );
  return data ?? null;
}

/** Pull a bounded set of tasks (at most SUPERSET_CAP) — one of the due view's windows. */
async function fetchSuperset(query: { filter: string; sort: string }): Promise<TaskCard[]> {
  const page = await fetchTaskPage({ ...query, limit: SUPERSET_CAP });
  return dedupById(page.tasks);
}

/**
 * One page of a smart view. There are two that list tasks — the inbox and the due row — and browsing completed
 * work is neither: that is a project's list view plus a `status:done` filter. The inbox and its archive are read
 * from core one page at a time. The due row is three day windows, so it pulls a bounded set for each and cuts
 * the `page` window out of them here.
 *
 * The last answer stands until the next one, within one view, as {@link useHeldTaskPage}'s does: a page still being
 * read has no total of its own, and a total of zero would send the pager back to the first page.
 */
export function useSmartView(viewId: string, page: number, pageSize: number): { tasks: TaskCard[]; total: number } {
  const { data, error } = useQuery<{ tasks: TaskCard[]; total: number }>(
    ["smartView", viewId, page, pageSize],
    () => fetchSmartView(viewId, page, pageSize),
  );
  const held = useRef<{ viewId: string; page: { tasks: TaskCard[]; total: number } } | null>(null);
  if (data) held.current = { viewId, page: data };
  else if (error !== undefined || held.current?.viewId !== viewId) held.current = null;
  return held.current?.page ?? { tasks: [], total: 0 };
}

/** Fetch one page of a smart view (the plain async that useQuery calls behind the hook). */
async function fetchSmartView(viewId: string, page: number, pageSize: number): Promise<{ tasks: TaskCard[]; total: number }> {
  if (viewId === "inbox") return fetchInboxPage(page, pageSize);
  if (viewId === "inbox-archived") return fetchInboxArchivedPage(page, pageSize);
  if (viewId === "due") {
    const full = await fetchDueTasks();
    return { tasks: full.slice(page * pageSize, (page + 1) * pageSize), total: full.length };
  }
  return { tasks: [], total: 0 };
}

/**
 * The due view: exactly the tasks the sidebar's badges counted, so pressing a warning lands on what it warned
 * about. The three windows are disjoint and already ordered by deadline, so pulling each one sorted by day and
 * concatenating them in `DUE_WINDOWS` order is the whole ordering — the list reads worst-overdue first and
 * tomorrow last, with no second sort to keep in step with the badge.
 */
async function fetchDueTasks(): Promise<TaskCard[]> {
  const windows = await Promise.all(DUE_WINDOWS.map((filter) => fetchSuperset({ filter, sort: "due" })));
  return windows.flat();
}

/**
 * One page of the inbox's archived tab: the inbox items archived on *this* machine, highest number first. Any item
 * can be unarchived back into the inbox. The tasks themselves are untouched, so one deleted since simply falls out.
 * Empty outside Tauri: the mock has no archive.
 */
async function fetchInboxArchivedPage(page: number, pageSize: number): Promise<{ tasks: TaskCard[]; total: number }> {
  if (!inTauri()) return { tasks: [], total: 0 };
  const r = await invoke<TaskPageDto>("inbox_archived_page", { limit: pageSize, offset: page * pageSize });
  return { tasks: r.tasks, total: r.totalMatched };
}

/**
 * One page of the inbox — "what I have to look at or act on": tasks on my human facet that an AI handed over and
 * nobody has started, or that an AI has commented on. Who is in it, the order (what came last first) and the unread
 * mark are core's. Membership does not depend on having read anything — clicking an item does not evict it;
 * archiving is the only way out.
 */
async function fetchInboxPage(page: number, pageSize: number): Promise<{ tasks: TaskCard[]; total: number }> {
  if (!inTauri()) {
    const full = mockInbox();
    return { tasks: full.slice(page * pageSize, (page + 1) * pageSize), total: full.length };
  }
  const r = await invoke<InboxPageDto>("inbox_page", { limit: pageSize, offset: page * pageSize });
  return { tasks: r.items.map(({ task, triggeredAt, unread }) => ({ ...task, triggeredAt, unread })), total: r.total };
}

/** The browser mock's inbox: the hand-overs alone, since the fixtures date no comment and archive nothing. */
function mockInbox(): TaskCard[] {
  return mockTaskPage({ filter: "assignee:me status:todo", sort: "order" }).tasks.filter(
    (t) => t.assignee?.kind === "human" && t.createdBy?.kind === "ai",
  );
}

/**
 * How many tasks the inbox holds, and the ids of those this device has yet to announce — what the nav badge and
 * arrival detection (`mailbox.ts`) go by without the view being open, and with no card read. Nothing before the
 * snapshot loads (the roster is the tell — it is filled only then). The mock announces nothing.
 */
export async function loadInboxStanding(): Promise<InboxStandingDto> {
  if (getSnapshot().roster.length === 0) return { total: 0, arrivals: [] };
  if (!inTauri()) return { total: mockInbox().length, arrivals: [] };
  return invoke<InboxStandingDto>("inbox_standing");
}

function dedupById(tasks: TaskCard[]): TaskCard[] {
  const seen = new Set<number>();
  const out: TaskCard[] = [];
  for (const t of tasks) {
    if (seen.has(t.id)) continue;
    seen.add(t.id);
    out.push(t);
  }
  return out;
}

/**
 * One token's value read as the CLI's comma-separated any-of (`status:todo,in_progress`, query.rs): the task
 * passes when any of the values named does. A value naming nothing narrows nothing, which is also how an axis
 * with none of its values chosen reaches here from the board's filters (`AMB-D-655`).
 */
function anyOf(value: string, test: (v: string) => boolean): boolean {
  const values = (value ?? "").split(",").filter(Boolean);
  return values.length === 0 || values.some(test);
}

/**
 * Whether the assignee answers to one value of an `assignee:` token: `none` is unassigned, `me`/`me-ai` resolve
 * by facet kind, a bare `human`/`ai` by kind too, and anything else is matched against the display name.
 */
function assigneeIs(t: TaskCard, value: string): boolean {
  if (value === "none") return !t.assignee;
  if (value === "me") return t.assignee?.kind === "human";
  if (value === "me-ai") return t.assignee?.kind === "ai";
  const v = value.toLowerCase();
  return t.assignee?.kind === v || t.assignee?.name?.toLowerCase() === v;
}

/** The mock's reading of one `due:` value against a task's day (the fixtures' TODAY stands in for the store's). */
function mockDueMatches(due: Schedule | null, value: string): boolean {
  const day = due ? scheduleDay(due) : "";
  switch (value) {
    case "none": return !day;
    case "any": return !!day;
    case "today": return day === TODAY;
    case "tomorrow": return day === addDays(TODAY, 1);
    case "overdue": return !!day && day < TODAY;
    default: return true;  // week, and any bare date: not asked for by a view, so left un-narrowed.
  }
}

/**
 * The browser-mock fallback (outside Tauri, i.e. iterating on the frontend alone). Filters the fixtures with a
 * subset of `task_page`'s grammar, evaluating only the tokens the views actually emit
 * (status/done/assignee/priority/due/dim). Words are not among them: the search is its own door now
 * ({@link useTaskSearchIds}), not a `text:` written into this expression.
 */
function mockMatches(t: TaskCard, q: TaskPageQuery): boolean {
  if (q.projectId && t.projectId !== q.projectId) return false;
  for (const token of (q.filter ?? "").split(/\s+/).filter(Boolean)) {
    const [key, value] = token.split(":");
    switch (key) {
      case "status": if (!anyOf(value, (v) => t.status === v)) return false; break;
      // `done:` asks whether the task is **closed**, not whether it was carried out (`AMB-D-397`).
      case "done": if (isClosed(t.status) !== (value === "true")) return false; break;
      // The mock's day arms: the three the due view asks for, read against the fixtures' fixed TODAY, the
      // timeline's "any day", and "no day at all", which the calendar and the timeline ask for.
      // An arm left unhandled would silently match everything, which reads on screen as a badge counting the
      // whole backlog.
      case "due": if (!mockDueMatches(t.due, value)) return false; break;
      case "priority": if (!anyOf(value, (v) => (t.priority ?? "none") === v)) return false; break;
      case "assignee": if (!anyOf(value, (v) => assigneeIs(t, v))) return false; break;
      // The fixtures carry no dimension assignments, so every task sits on no value of any axis: only
      // `dim:<axis>=none` lets one through. The board writes its classification chips into its queries,
      // and this is what those answer here.
      case "dim": if (!token.endsWith("=none")) return false; break;
      // Unsupported tokens are ignored — the mock is an approximation for iterating.
      default: break;
    }
  }
  return true;
}

function mockSort(tasks: TaskCard[], sort: string): TaskCard[] {
  const desc = sort.startsWith("-");
  const key = sort.replace(/^-/, "");
  const cmp = (a: TaskCard, b: TaskCard): number => {
    switch (key) {
      case "completed": {
        const av = a.completedAt ?? "", bv = b.completedAt ?? "";
        if (av === bv) return 0;
        if (!av) return 1;     // None sinks to the bottom (ascending)
        if (!bv) return -1;
        return av < bv ? -1 : 1;
      }
      case "due": {
        if (!a.due && !b.due) return 0;
        if (!a.due) return 1;  // No day sinks to the bottom (ascending), as the store's own `due` sort does
        if (!b.due) return -1;
        return compareDue(a.due, b.due);
      }
      case "title": return a.title.localeCompare(b.title);
      default: return 0;       // order/created/list keep the fixture order (stable in the mock).
    }
  };
  const out = [...tasks].sort(cmp);
  return desc ? out.reverse() : out;
}

function mockDecisionPage(q: DecisionPageQuery): DecisionPage {
  const inState: Record<DecisionStateDto, (d: Decision) => boolean> = {
    draft: (d) => d.draft,
    decided: (d) => d.status === "decided",
    rejected: (d) => d.status === "rejected",
    superseded: (d) => d.supersededBy.length > 0,
  };
  const text = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);
  const newest = (a: Decision, b: Decision) => text(b.createdAt, a.createdAt) || b.id - a.id;
  const decided = (a: Decision, b: Decision) => text(a.decidedAt ?? a.createdAt, b.decidedAt ?? b.createdAt);
  const compare: Record<DecisionOrderDto, (a: Decision, b: Decision) => number> = {
    createdDesc: newest,
    numberDesc: (a, b) => b.id - a.id,
    numberAsc: (a, b) => a.id - b.id,
    decidedDesc: (a, b) => decided(b, a) || newest(a, b),
    decidedAsc: (a, b) => decided(a, b) || newest(a, b),
  };
  const matched = getSnapshot().decisions
    .filter((d) => d.project?.id === q.projectId)
    // The list writes nothing but classification into the filter, and nothing is classified out here.
    .filter(() => !q.filter)
    .filter((d) => !q.states?.length || q.states.some((s) => inState[s](d)))
    .filter((d) => !q.ids || q.ids.includes(d.id) || d.id === q.pin)
    .sort((a, b) => Number(b.id === q.pin) - Number(a.id === q.pin) || compare[q.order ?? "createdDesc"](a, b));
  const offset = q.offset ?? 0;
  return {
    decisions: matched.slice(offset, offset + (q.limit ?? matched.length)),
    totalMatched: matched.length,
  };
}

function mockTaskPage(q: TaskPageQuery): TaskPage {
  const ids = q.ids ? new Set(q.ids) : null;
  const matched = mockSort(
    getSnapshot().tasks.filter((t) => mockMatches(t, q) && (!ids || ids.has(t.id) || t.id === q.pin)),
    q.sort ?? "order",
  ).sort((a, b) => Number(b.id === q.pin) - Number(a.id === q.pin));
  const offset = q.offset ?? 0;
  const limit = q.limit ?? matched.length;
  return { tasks: matched.slice(offset, offset + limit), totalMatched: matched.length, dependencies: [] };
}
