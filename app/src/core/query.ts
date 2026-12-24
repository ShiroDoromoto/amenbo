// The GUI's own query layer.
//
// A domain read is expressed as a key plus a fetcher, and every subscriber of the same key shares one
// result. No HTTP-oriented query library: this app's source of truth is a local SQLite behind a Tauri
// command — there is no URL and no HTTP cache, so such a library's assumptions do not hold.
//
// The cache is bounded (mounted entries plus a small LRU):
//   - A subscribed key (subscribers non-empty = mounted) stays resident, and every subscriber shares the
//     same state object.
//   - When the last subscriber unmounts, subscribers goes empty and the key falls back to a small
//     LRU (QUERY_LRU_MAX). A remount paints the cached result immediately and revalidates behind it
//     (no blank flash).
//   - Past the LRU cap, the oldest entry is dropped (nothing stays resident without bound).
//
// **Liveness is subscribers and nothing else** — never keep a second tally such as a refcount. Two tallies
// drift, and the moment they do you get an entry that is on screen yet outside every invalidation path
// (that query is never refetched again). Making the subscriber set itself the sole liveness condition
// means "has subscribers but is not live" cannot be expressed. Eviction likewise happens only when
// subscribers is empty, which closes the other path too: a subscribed entry being replaced by a different
// object, leaving its subscribers orphaned.
//
// Each subscriber brings its own fetcher, and a refetch runs one that is still on the entry's key. A single
// fetcher shared by the entry would be the last subscriber's: once that subscriber moved to another key, the
// old key would be refetched with the new key's arguments and cache another item's data under it.
//
// Invalidation: a write refetches just the matching keys via `invalidateQueries`, from its ack (affected
// ids + scope). An external write (store-changed) folds the rows the **change feed** names into scopes and
// refetches only the keys that touch them via `invalidateScopes` (`core/changes`). Only read-state changes,
// and the case where the feed cannot say what changed (gap → reconcile), reach for the coarse
// `invalidateAllQueries`. This layer never subscribes to the snapshot itself.
//
// A key has at most one fetch in flight. An invalidation that lands while it is still running starts no
// second fetch; it only marks the entry, and once the running fetch settles (resolved or rejected) the key is
// fetched exactly once more. Repeated store changes during a slow read would otherwise stack the same read
// on the store's queue and hold up every other read behind it, while the one fetch after settling still
// guarantees a read that starts after the last change.
//
// A subscriber can be mounted and off the screen (`useQuery`'s `visible`). It stays a subscriber, so the key
// stays live, but it starts no fetch once the key has an answer. A refetch that finds nobody to run it only
// marks the entry `stale`, and the first subscriber to come back on the screen fetches it once.
//
// Key convention (QueryKey = an array of primitives; the first element is the namespace, and targeted
// invalidation narrows on that prefix):
//   ["taskPage", projectId, filter, sort, limit, offset, ids, pin]  one page of a list/timeline, or the board's closed column
//   ["boardPage", projectId, filter, ids, pin]            the first cards of the board's open columns, with their totals
//   ["taskDueSpan", projectId, filter, ids]               the first and the last day matching tasks are due
//   ["taskDueDays", projectId, filter, from, to, ids, pin]  each day's total and first tasks, for the calendar
//   ["taskSearch", projectId, text]                       the ids a word search found
//   ["smartView", viewId, page, pageSize, me]             one page of a smart view
//   ["task", id]                                          a single task
//   ["decisionEdgeCandidates", decisionId, text]          the decisions an edge can be drawn to from one
//   ["decisionPage", projectId, filter, states, order, limit, offset, ids, pin]  one page of the decision list
import { useEffect, useReducer, useRef } from "react";

export type QueryKey = ReadonlyArray<string | number | boolean | null | undefined>;

export interface QueryState<T> {
  data: T | undefined;
  loading: boolean;
  error: unknown;
}

// Stable reference before the first load (the initial state of every entry, and what useQuery returns pre-mount).
const INITIAL: QueryState<unknown> = { data: undefined, loading: true, error: undefined };

/**
 * A subscriber's fetcher. It returns null where its subscriber has no fetch to run, so the entry asks the next
 * one: once the subscriber renders a key other than the one it subscribed with (between that render and the
 * effect cleanup that unsubscribes it), and while it is off the screen and the entry is already `answered`.
 */
type Fetcher = (answered: boolean) => Promise<unknown> | null;

interface Entry {
  state: QueryState<unknown>;               // Stable reference. Swapped for a new object only when the contents change.
  subscribers: Map<() => void, Fetcher>;    // Re-render trigger → fetcher of each subscribed hook. **Non-empty = live** (the sole liveness condition).
  version: number;                          // Fetch generation. Discards stale (out-of-order) resolutions.
  inFlight: boolean;                        // A fetch for this key is running; a revalidate meanwhile only sets `again`.
  again: boolean;                           // An invalidation arrived during the running fetch: fetch once more when it settles.
  stale: boolean;                           // A refetch found no subscriber to run it: fetch when one comes back on the screen.
}

/** live = it has subscribers. What gets invalidated, and what may be evicted, both follow from this one predicate. */
function isLive(e: Entry): boolean {
  return e.subscribers.size > 0;
}

// How many entries we keep after unmount. Each entry is one page or one item of bounded data. Set it small
// enough to overflow while merely moving between projects, views and the task detail pane, and every remount
// pays a blank flash followed by a full refetch behind it. Only subscribed entries are resident; this is the
// "recently seen" holding area, so it can afford to be generous (the cap is what stops unbounded residency).
const QUERY_LRU_MAX = 128;

const cache = new Map<string, Entry>();
/** Keys held with zero subscribers (oldest first: the head is the next eviction candidate). */
const lru: string[] = [];

function serializeKey(key: QueryKey): string {
  return JSON.stringify(key);
}

/** Refetch the live entries (those with subscribers) whose key matches the predicate (targeted invalidation from a write ack). */
export function invalidateQueries(pred: (key: QueryKey) => boolean): void {
  for (const [keyStr, e] of cache) {
    if (isLive(e) && pred(JSON.parse(keyStr) as QueryKey)) revalidate(keyStr);
  }
}

/** Refetch every live entry (coarse invalidation for changes we cannot target, such as read-state). */
export function invalidateAllQueries(): void {
  for (const [keyStr, e] of cache) {
    if (isLive(e)) revalidate(keyStr);
  }
}

/**
 * Targeted invalidation for external writes (store-changed). Refetches only the live queries that touch
 * `scopes`, folded from **the rows the change feed named**. The scope vocabulary has two suppliers —
 * `DATASET_SCOPES` in `core/changes` (the feed side) and `WriteAck.scopes` (our own writes) — and this is
 * its single consumer. It is not called when the feed cannot say what changed; that case falls through to
 * the full refetch of `reconcile("gap")`. The key→scope mapping errs on the safe side: an archived-projects
 * listing goes stale both on project-row changes and on changes to the task counts it shows, so it watches
 * both; and attachments cannot be narrowed from the key down to a row id, so any external write in the
 * attachment scope (CLI `attach` and the like) refetches every open viewer.
 */
export function invalidateScopes(scopes: ReadonlySet<string>): void {
  invalidateQueries((key: QueryKey) => {
    const watched = SCOPE_WATCHERS[String(key[0])];
    return watched !== undefined && watched.some((s) => scopes.has(s));
  });
}

/**
 * Ask again whether to ask for setup. The build that turns the answer to `false` is written down by a
 * setup, or comes back on a send that runs in its own process (`AMB-D-1167`), and the row it is written to
 * is not on the change feed — so nothing would ever tell this window by name. The store watcher calls this
 * on every commit the feed names no row for, the band also calls it on a timer while it is up, and the
 * screen that runs setup calls it once the press is answered.
 */
export function recheckSetupAgain(): void {
  invalidateQueries((key) => key[0] === "viewer-setup-again");
}

/**
 * Key namespace → the scopes whose external change leaves it stale (any one of them refetches it). A
 * namespace missing here is never refetched by a write from outside the window, so every namespace
 * `mutations`' ack table refetches has to be here too — `query.test` holds the two against each other.
 */
export const SCOPE_WATCHERS: Readonly<Record<string, readonly string[]>> = {
  // A page of cards, each with its classification, narrowed by the project's axes among the rest. The axes,
  // their values and the assignments all fold to "tasks".
  taskPage: ["tasks"],
  boardPage: ["tasks"],
  taskDueSpan: ["tasks"],
  taskDueDays: ["tasks"],
  // The ids a word search found: a task written, commented on or filed elsewhere may match now, or no longer.
  taskSearch: ["tasks"],
  smartView: ["tasks"],
  task: ["tasks"],
  // The commit SHAs recorded on a task, on its detail pane. `task commit add` is typed at the
  // terminal, and `task_commit` folds to "tasks" (`core/changes`).
  commits: ["tasks"],
  // Both ends of a task's dependencies, on its detail pane, with each other task's title and status.
  taskDependencies: ["tasks"],
  archivedProjects: ["projects", "tasks"],
  // An edge drawn or removed, or a decision written or retitled, changes what an edge can be drawn to.
  decisionEdgeCandidates: ["decisions"],
  decision: ["decisions"],
  decisionComments: ["decisions"],
  // A page of the decision list, narrowed by the project's axes as well as by the decisions' own state.
  // The axes and their values fold to "tasks" whichever side carries them, so it watches both: a value
  // deleted from the CLI has to reach it, or the page stays narrowed by a value that is gone.
  decisionPage: ["decisions", "tasks"],
  attachments: ["attachments"],
  // A page of hits is drawn from every face at once — a task's words, a decision's, a comment on
  // either, an axis label, an attachment's name — so it goes stale on any of the scopes those sit in.
  search: ["tasks", "decisions", "attachments"],
  // The Viewer's pane. What moves under it from outside this window is `viewer setup` writing the
  // three fields the state is read from, which folds to this scope. The queue's length and the date
  // of the last send are **not** on the feed: the queue moves on every write a carrier reads out, so
  // putting it there would double the feed for a number a person glances at rather than watches.
  "viewer-state": ["viewer"],
  "viewer-pairing": ["viewer"],
  // Whether to ask for setup again. A setup from the CLI moves it the same way; the build it writes down,
  // and the one a send brings back, do not reach the feed, so the store watcher asks again on an empty
  // page of the feed, and the band also asks again on a timer while it is up (`recheckSetupAgain`).
  "viewer-setup-again": ["viewer"],
  // The device's shelf of notification targets, and one project's notification pane. Both are moved
  // from the CLI (`notify target-add`, `notify on`, `notify use` …), which the feed folds here.
  "notify-targets": ["notifyTargets"],
  "project-notify": ["projectNotify"],
  // The "running" tab's rows. What moves them is a run being launched, moving on to its next step
  // or ending — every one of which is a row of `automation_run`, of the stretch it is spending on
  // a task, or of the steps it has opened (`core/changes`).
  automationRuns: ["automationRuns"],
  // What keeps a waiting run waiting (`AMB-D-999`): the tasks it could take but for what stops them.
  // Every one of those reasons — a value closed, a blocker finished, a decision settled, a start day,
  // a creation ended — folds to "tasks"; the run moving on is what ends the wait.
  heldBack: ["tasks", "automationRuns"],
  // One launch as its pane draws it: its runs and its roles' headcounts move with the runs, the tasks
  // waiting for each role with the tasks, and a role's name and icon with the definition.
  launchState: ["automationRuns", "tasks", "automations"],
  // The library the "actions" tab draws. It moves on two kinds of row — the action itself, and a
  // step being pointed at one or away from one, which is what the count beside each action is —
  // and both fold to this scope.
  automationActions: ["automationActions"],
  // One action's whole definition, as its build screen reads it. The same scope: every row that
  // definition is built from — a step, a line between two of them, a declaration — folds there
  // (`core/changes`), and what goes stale is the whole answer.
  automationAction: ["automationActions"],
  // The "automations" tab's list, one automation's whole definition, and whether it could be
  // started. `automation add` / `automation update` at the terminal fold to this scope, and so does
  // every table the definition is built in (`core/changes`).
  automations: ["automations"],
  automation: ["automations"],
  automationLaunchCheck: ["automations"],
  // Every trigger as the "triggers" tab lists it: a trigger written or switched and a hold of the
  // triggers fold to "automations", a launch paused and a start waiting to "automationRuns", and the
  // tasks a condition counts to "tasks".
  automationTriggers: ["automations", "automationRuns", "tasks"],
  // How many tasks a trigger's condition counts as it is typed: the tasks move it, and so does a
  // role of the automation going away.
  automationTriggerCount: ["tasks", "automations"],
  // Which required axes a trigger's classification, as it is pressed, leaves empty: an axis made
  // required or a value added acks with "tasks", and the automation moving with "automations".
  automationTriggerAxesEmpty: ["tasks", "automations"],
  // What a launch asks for: the entry's settings, and the project's axes and their values.
  automationLaunchAsks: ["automations", "tasks"],
  // The roles a project's tasks can be worked under, read off its automations' roles — every row of
  // which folds to this scope.
  projectRoles: ["automations"],
  // The folders a project is bound to. A binding folds to "projects"; whether the folder is still on
  // disk is not on the feed at all.
  boundFolders: ["projects"],
};

function setState(e: Entry, next: QueryState<unknown>): void {
  e.state = next;
  for (const l of e.subscribers.keys()) l();
}

/** Subscribe, creating the entry if it is absent. The listener goes onto the entry we return — that is where it becomes live. */
function subscribe(keyStr: string, listener: () => void, fetcher: Fetcher): Entry {
  let e = cache.get(keyStr);
  if (!e) {
    e = { state: INITIAL, subscribers: new Map(), version: 0, inFlight: false, again: false, stale: false };
    cache.set(keyStr, e);
  }
  e.subscribers.set(listener, fetcher);
  const i = lru.indexOf(keyStr);
  if (i !== -1) lru.splice(i, 1); // A remount takes it off the eviction list (the cached result gets reused).
  return e;
}

/**
 * Unsubscribe. **It removes from the very entry it added to** (never looking the key up again), so one
 * subscriber's bookkeeping cannot take another's down with it: no double release, and no release ordering,
 * can kill a live entry. Only a key whose last subscriber left falls back to the LRU.
 */
function unsubscribe(keyStr: string, e: Entry, listener: () => void): void {
  e.subscribers.delete(listener);
  const cur = cache.get(keyStr);
  if (!cur || isLive(cur)) return; // Someone is still watching it (or it is already gone): do not evict.
  if (!lru.includes(keyStr)) lru.push(keyStr);
  while (lru.length > QUERY_LRU_MAX) {
    const old = lru.shift();
    if (old === undefined) break;
    const oe = cache.get(old);
    if (oe && !isLive(oe)) cache.delete(old); // Evict only with zero subscribers, so a live entry is never swapped out.
  }
}

function revalidate(keyStr: string): void {
  const e = cache.get(keyStr);
  if (e) refetch(e);
}

/**
 * Fetch the entry with a fetcher still on its key, unless one of its fetches is already running — then only
 * mark it, and fetch once more when that one settles. The follow-up asks the subscribers of that moment for a
 * fetcher, never reusing the one the first fetch ran (that subscriber may have moved to another key since).
 * Where no subscriber has a fetch to run, the entry is left marked `stale`.
 */
function refetch(e: Entry): void {
  if (e.inFlight) {
    e.again = true;
    return;
  }
  const answered = e.state.data !== undefined || e.state.error !== undefined;
  let fetching: Promise<unknown> | null = null;
  for (const f of e.subscribers.values()) {
    fetching = f(answered);
    if (fetching) break;
  }
  // Every subscriber is off the screen, or has moved off this key and is about to be released by its cleanup.
  e.stale = !fetching;
  if (!fetching) return;
  const v = ++e.version;
  e.inFlight = true;
  if (!e.state.loading) setState(e, { ...e.state, loading: true }); // Keep the cached data, mark it as refetching.
  fetching
    .then((data) => { if (e.version === v) setState(e, { data, loading: false, error: undefined }); })
    .catch((error) => { if (e.version === v) setState(e, { ...e.state, loading: false, error }); })
    .finally(() => {
      e.inFlight = false;
      if (!e.again) return;
      e.again = false;
      refetch(e); // Runs nothing if every subscriber has left, or gone off the screen, meanwhile.
    });
}

/**
 * The fetcher a hook hands to the entry of `subscribedKey`: its latest one, but only while the hook still renders
 * that key, and off the screen only for the first answer — so what is scrolled to is not blank on the way in.
 */
function fetcherFor(
  subscribedKey: string,
  keyRef: { readonly current: string },
  fetcherRef: { readonly current: () => Promise<unknown> },
  visibleRef: { readonly current: boolean },
): Fetcher {
  return (answered) =>
    keyRef.current === subscribedKey && (visibleRef.current || !answered) ? fetcherRef.current() : null;
}

/**
 * Subscribe to a domain read as a key plus a fetcher. Subscribers of the same key share one result, and the
 * cache is bounded (mounted entries plus a small LRU). A key change, a mount, or a coarse invalidation
 * triggers a refetch.
 * **As long as it renders, the subscription is re-established** (self-healing). If a query that is on screen
 * drops out of the live set, no invalidation ever reaches it again and that view freezes stale. This layer
 * **always repairs "on screen but not live" on the very next render** — without having to know where it came
 * undone.
 *
 * `visible: false` is for a subscriber kept mounted while it is off the screen: it keeps showing the answer it
 * has, and what went stale meanwhile is fetched once when it is visible again.
 */
export function useQuery<T>(
  key: QueryKey,
  fetcher: () => Promise<T>,
  { visible = true }: { visible?: boolean } = {},
): QueryState<T> {
  const keyStr = serializeKey(key);
  const fetcherRef = useRef(fetcher);
  fetcherRef.current = fetcher; // Refresh on every render (the fetcher closes over its arguments = props).
  const keyRef = useRef(keyStr);
  keyRef.current = keyStr;
  const visibleRef = useRef(visible);
  visibleRef.current = visible;
  const [, force] = useReducer((c: number) => c + 1, 0);

  useEffect(() => {
    const e = subscribe(keyStr, force, fetcherFor(keyStr, keyRef, fetcherRef, visibleRef));
    revalidate(keyStr); // Refetch on mount / key change (on an LRU hit, show the old value and update behind it).
    return () => unsubscribe(keyStr, e, force);
  }, [keyStr]);

  // Back on the screen: fetch what went stale while nobody could. The first subscriber to get here clears the
  // mark by starting the fetch, so the others on the key start none.
  useEffect(() => {
    if (visible && cache.get(keyStr)?.stale) revalidate(keyStr);
  }, [visible, keyStr]);

  // Self-healing (no deps = every render). If our listener is not on the cached entry, invalidation will never
  // reach this query again = it stays on screen and permanently stale. Re-subscribe and refetch. In the healthy
  // case this costs one Map lookup plus one Map membership check (a constant per render).
  useEffect(() => {
    const cur = cache.get(keyStr);
    if (cur && cur.subscribers.has(force)) return;
    // That this happened at all is the anomaly, so leave a trace (next time we hit it, we know which key came undone).
    console.warn(`[query] resubscribed a displayed query that had lost its subscription: ${keyStr}`);
    subscribe(keyStr, force, fetcherFor(keyStr, keyRef, fetcherRef, visibleRef));
    revalidate(keyStr);
  });

  // Before mount (effects have not run) we paint an LRU-retained entry if there is one, else INITIAL. State
  // changes land via setState→subscribers→force, and an entry's state reference is swapped only when it actually
  // changes (stable rendering).
  const e = cache.get(keyStr);
  return (e ? e.state : INITIAL) as QueryState<T>;
}

/**
 * The raw cache, for diagnostics and regression tests. It is the only way to inspect liveness (each entry's
 * subscriber count) on the spot when a view freezes, and the way a test can manufacture the "on screen but
 * unsubscribed" state. Do not touch it from product code.
 */
export const __queryCache: ReadonlyMap<string, { subscribers: Map<() => void, unknown> }> = cache;
