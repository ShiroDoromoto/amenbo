// Incremental reads of the change feed. Core emits "which row changed, and how" on the same seam as the write
// transaction; this pulls only what lies past the cursor. Neither values nor bodies ride along (by design), so
// the caller re-reads the changed rows from the source of truth.
//
// The cursor lives in this module, and memory is enough for it: after a restart the snapshot reads the store
// whole, so take the cursor **before** that read and resume from there (a change that slips into the gap between
// the two stays ahead of the cursor — it is seen twice, never lost; the other order loses it forever). It is
// taken only for a read that re-reads every query as well; a narrower read leaves it where it is, so the rows
// past it are still read off the feed.
//
// When the feed cannot say what changed, it says so. Every condition under which `drainChanges` returns `gap` is
// exactly that:
//   - the cursor expired (truncation dropped rows we had not read)
//   - no cursor, or the feed cannot be read (just after startup, or a failed IPC). This round returns gap, but
//     the position is re-established — losing it for good would retire the feed and turn every wake into a full
//     re-read.
//   - an unknown dataset (a new table with nowhere to fold into)
//   - too much has piled up (a full re-read is cheaper than draining the pages)
// The caller (`readStoreChange` in `snapshot`) reads this and falls to `reconcile("gap")`.
import { inTauri } from "./snapshot";
import { invoke } from "./ipc";

/** One changed row: the bare fact that `rowId` in `dataset` was `op`-ed, and nothing more. */
export interface ChangeRow {
  dataset: string;
  rowId: number;
  op: "insert" | "update" | "delete";
}

/** The changes past a cursor — what the `changes_since` command returns. */
interface Changes {
  rows: ChangeRow[];
  /** The cursor to hand back on the next call. */
  cursor: number;
  /** The page was cut short: pull the rest with the returned cursor. */
  more: boolean;
  /** The cursor expired (truncation dropped unread rows). An empty answer must not be read as "no change". */
  expired: boolean;
}

/**
 * dataset (the table the feed names) → the scope whose queries it invalidates. It follows the `WriteAck` scope
 * vocabulary (`tasks` / `decisions`), adding only the surfaces that are neither (attachments, projects). The
 * scopes land in `query.invalidateScopes`.
 *
 * A dataset that is not listed here **is not folded — it falls to gap**: dropping it silently would freeze the
 * screen on stale data for that one table alone. Add a table, add it here.
 */
const DATASET_SCOPES: Readonly<Record<string, readonly string[]>> = {
  task: ["tasks"],
  task_comment: ["tasks"], // the comment count shows on the task card
  task_commit: ["tasks"], // the recorded commit SHAs show on the task detail pane
  task_dependency: ["tasks"], // adding or dropping one changes the ready/blocked display
  dimension: ["tasks"],
  dimension_value: ["tasks"],
  task_dimension_value: ["tasks"], // a dimension value is a board column and a list filter
  // A decision's own row and its edges fold to "tasks" as well: a task linked to a decision is
  // ready only once that decision is written, decided and not superseded, and its card draws the
  // decision's title — so finishing, rejecting, reopening, retitling or superseding one from the CLI
  // moves the board's cards too.
  decision: ["decisions", "tasks"],
  decision_comment: ["decisions"],
  decision_edge: ["decisions", "tasks"],
  decision_dimension_value: ["decisions"], // what a decision is classified as, on its own pane
  decision_task_link: ["tasks", "decisions"], // shows on both (a task's decision badge, a decision's linked tasks)
  // The session a task or a decision was made in (`AMB-D-897`). It is drawn on the owner's detail
  // pane, so it folds to the owner's scope — and it is written once, in the same transaction as the
  // owner, so the fold costs nothing that creation was not already paying.
  task_made_in: ["tasks"],
  decision_made_in: ["decisions"],
  attachment: ["attachments"],
  project: ["projects"],
  // Amenbo's own credentials (`AMB-D-884`). The value is never drawn; what is drawn is whether one is
  // set, and for the Viewer that answer *is* the screen — a device with no server and one with a server
  // are two different panes, and the three fields setup writes are what tells them apart. So it folds to
  // the Viewer's scope: the CLI's `viewer setup` is the ordinary way this arrives while the pane is open.
  // The notification shelf reads a credential the same way — whether a target's webhook or password is
  // set is what its row says — so a secret saved from the CLI moves that shelf too.
  secret: ["viewer", "notifyTargets"],
  // The notification tables (`AMB-D-885`): the device's shelf of targets, drawn under the device's
  // settings, and the three a project's own row is written on, drawn on a project's notification pane.
  // A project choosing or dropping a target moves both — the shelf says how many projects use each one.
  notify_target: ["notifyTargets"],
  project_notify: ["projectNotify"],
  project_notify_target: ["projectNotify", "notifyTargets"],
  project_notify_event: ["projectNotify"],
  // This device's own tables (`AMB-D-856`). None of them travels anywhere, and all three are written by
  // the CLI and drawn here: the folders a project is bound to, and the two answers given for it. They
  // fold to the project they are about, which is the surface each of them is on.
  binding_project_dir: ["projects"],
  hook_optout: ["projects"],
  harness_consent: ["projects"],
  // The thirteen tables an automation's definition is built in. Most of them are what the build screen
  // reads as one answer — the definition is fetched whole and its picture, its panel and its launch
  // check all walk it (`core/automations`) — so they share one scope. A run's own tables are the
  // exception below, naming the scopes the band and the "running" tab read.
  automation: ["automations"],
  // A saved version of an automation. A save from the CLI writes this row alone, and the running pane
  // reads the newest saved version off it to say which one a run switches to next round — so it moves
  // the automation's surfaces like the definition's own rows.
  automation_version: ["automations"],
  // The library and the three layers' seams. The "actions" tab draws every action with how many
  // automations place it, so a placement being drawn or taken off moves that list as surely as the
  // action's own row does — and a step, a way out, a port and a setting are all read through the
  // action a spot on some picture stands on (`AMB-D-949`).
  automation_action: ["automationActions"],
  // A saved version of an action. Written in the same transaction as the save, whose own rows already
  // move both surfaces, and no screen reads the copy yet — so it is folded to nothing.
  automation_action_version: [],
  automation_placement: ["automationActions", "automations"],
  // Who carries a step out is read on the automation's definition alone; the library does not show it.
  automation_placement_step: ["automations"],
  // The roles defined in an automation are read on its definition alone, as who carries a step out is.
  automation_role: ["automations"],
  // An automation's triggers are read on the automation alone, as its roles are.
  automation_trigger: ["automations"],
  // The classification a failed round's task is filed with is read on the automation alone, as its
  // triggers are.
  automation_failure_value: ["automations"],
  // The classification of the task a trigger files is read on the automation alone, as its triggers are.
  automation_trigger_value: ["automations"],
  automation_action_step: ["automationActions", "automations"],
  automation_cfg: ["automationActions", "automations"],
  automation_exit: ["automationActions", "automations"],
  automation_port: ["automationActions", "automations"],
  // The files a step is handed to read belong to the step, so they move what the step does.
  automation_step_file: ["automationActions", "automations"],
  // So do the MCP servers a clean-room step is handed.
  automation_step_mcp: ["automationActions", "automations"],
  automation_edge: ["automationActions", "automations"],
  // A wire is made on either picture — between two spots of an automation, or between two steps
  // inside one action (`AMB-D-949`) — and what it feeds is marked on both, so it moves both surfaces.
  automation_wire: ["automationActions", "automations"],
  // A launch opening, pausing or ending moves what the "running" tab says of the runs it holds.
  automation_launch: ["automationRuns"],
  // How many are in each role for one launch. Changing it moves the seats the run's pane draws.
  automation_launch_role: ["automationRuns"],
  // A pending start a trigger wrote for a role started by a trigger waits for a seat in a run, so it
  // folds to the scope of the "running" tab, as the runs do.
  automation_pending_start: ["automationRuns"],
  // The triggers held, of every project or of one. A hold moves the triggers listed — which of them
  // are held back, and so when the next one starts — and that list is read under "automations".
  automation_trigger_hold: ["automations"],
  // A run being launched, moving on or ending moves the row the "running" tab draws for it.
  automation_run: ["automationRuns"],
  // The stretch a run is spending on one task, and each step it opens. Both move what the "running"
  // tab says a run is on — which task, which step, how far in — so both fold to that tab's scope.
  automation_run_task: ["automationRuns"],
  automation_run_step: ["automationRuns"],
  automation_run_value: [],
  // A task a round filed for another role. It moves the line the run's pane draws between two roles,
  // and the title the build screen names the task a role passes on by — the one last passed on.
  automation_run_pass: ["automationRuns", "automations"],
};

/**
 * The scopes nothing in the snapshot is read from. The snapshot (`build_snapshot`) holds the projects with
 * their open-task counts and the activity ledger, so `tasks`, `decisions` and `projects` move it; the scopes
 * listed here are read by their own queries alone, so a wake that names nothing else refetches those queries
 * and leaves the snapshot as it is. The list names what may be skipped rather than what must be read, so a
 * scope added later re-reads the snapshot until it is listed here.
 */
const SCOPES_OUTSIDE_SNAPSHOT: ReadonlySet<string> = new Set([
  "attachments",
  "viewer",
  "notifyTargets",
  "projectNotify",
  "automations",
  "automationActions",
  "automationRuns",
]);

/** Whether any of `scopes` is read into the snapshot, so that the snapshot has to be read again. */
export function touchesSnapshot(scopes: ReadonlySet<string>): boolean {
  for (const s of scopes) if (!SCOPES_OUTSIDE_SNAPSHOT.has(s)) return true;
  return false;
}

/**
 * Fold changed rows into the set of scopes to invalidate. `unknown` means a dataset arrived that `DATASET_SCOPES`
 * has no home for: it cannot be folded, so the caller falls to gap.
 */
export function foldScopes(rows: readonly ChangeRow[]): { scopes: Set<string>; unknown: boolean } {
  const scopes = new Set<string>();
  for (const row of rows) {
    const mapped = DATASET_SCOPES[row.dataset];
    if (!mapped) return { scopes: new Set(), unknown: true };
    for (const s of mapped) scopes.add(s);
  }
  return { scopes, unknown: false };
}

/** How many pages one incremental read will drain. Past that, a full re-read is cheaper than finishing the drain. */
const MAX_PAGES = 20;

/** Our position in the feed. `null` = never taken (startup, or a failed read) = we cannot say what changed. */
let cursor: number | null = null;

/** Whether we hold a position in the feed. Without one, a read of the store has to take one first. */
export function hasChangeCursor(): boolean {
  return cursor !== null;
}

/**
 * Note where the feed currently ends. Call this **before** reading the store whole, and only then — every query
 * is re-read too, so whatever the feed held up to here is already covered; from then on `drainChanges` returns
 * only what came after. A narrower read must not call it: it would skip rows nobody has read yet. Outside Tauri
 * (the mock) there is no feed, so it sits at 0 and nothing arrives.
 */
export async function takeChangeCursor(): Promise<void> {
  if (!inTauri()) {
    cursor = 0;
    return;
  }
  try {
    const head = await invoke<number>("change_cursor");
    cursor = typeof head === "number" ? head : null; // a non-number is no position at all — same as never taken
  } catch {
    cursor = null; // no position means the next wake is a gap, which is the safe side
  }
}

/** The folded result of a drain. On `gap` the scopes are empty and the caller re-reads the source of truth. */
export interface DrainedChanges {
  scopes: Set<string>;
  gap: boolean;
}

const GAP: () => DrainedChanges = () => ({ scopes: new Set(), gap: true });

/**
 * Drain the changes past the cursor, page by page, fold them into the set of scopes they touched, and advance the
 * cursor. O(number of changes) — `gap` (and with it a full re-read by the caller) only when we cannot say what
 * changed. A round with no position (just after startup, or after an earlier IPC failure) re-establishes one
 * before returning gap; otherwise the feed would never be used again and every wake from then on would be a full
 * re-read.
 */
export async function drainChanges(): Promise<DrainedChanges> {
  if (!inTauri()) return GAP();
  if (cursor === null) {
    await takeChangeCursor();
    return GAP();
  }
  const scopes = new Set<string>();
  let at = cursor;
  for (let page = 0; page < MAX_PAGES; page++) {
    let res: Changes;
    try {
      res = await invoke<Changes>("changes_since", { cursor: at, limit: null });
    } catch {
      cursor = null; // the feed is unreadable, so our position is lost; the next round starts from gap too
      return GAP();
    }
    if (res.expired) {
      cursor = res.cursor; // after the re-read we can resume from where the feed now begins
      return GAP();
    }
    at = res.cursor;
    const folded = foldScopes(res.rows);
    if (folded.unknown) {
      cursor = at; // a table we cannot fold: leave it to the full re-read, but keep the cursor moving
      return GAP();
    }
    for (const s of folded.scopes) scopes.add(s);
    if (!res.more) {
      cursor = at;
      // An empty set of scopes is an answer, not a failure: the feed spoke, and it named nothing — a
      // commit of the store's own bookkeeping, which no dataset covers (the drive reclaiming the outbox
      // it walked, a `store_meta` scalar). The two writes that reach no row at all — a whole-file swap,
      // and `config.json` — are told apart by the caller off the signature's own legs (`AMB-D-856`), so
      // they are no longer guessed at from here.
      return { scopes, gap: false };
    }
  }
  cursor = at;
  return GAP(); // too much piled up
}
