import { beforeEach, describe, it, expect, vi } from "vitest";

const invoke = vi.fn();
vi.mock("./ipc", () => ({ invoke: (cmd: string, args?: unknown) => invoke(cmd, args) }));
vi.mock("./snapshot", () => ({ inTauri: () => true }));

import { drainChanges, foldScopes, takeChangeCursor, touchesSnapshot, type ChangeRow } from "./changes";

const row = (dataset: string): ChangeRow => ({ dataset, rowId: 1, op: "update" });

/** One `changes_since` response. */
const page = (rows: ChangeRow[], cursor: number, more = false, expired = false) => ({
  rows,
  cursor,
  more,
  expired,
});

describe("foldScopes — folding datasets into invalidation scopes", () => {
  it("all task-side tables fold into tasks (comments, dependencies, dimension assignments included)", () => {
    const { scopes, unknown } = foldScopes([
      row("task"),
      row("task_comment"),
      row("task_dependency"),
      row("task_dimension_value"),
    ]);
    expect(unknown).toBe(false);
    expect([...scopes]).toEqual(["tasks"]);
  });

  it("decision-side tables fold into decisions", () => {
    const { scopes } = foldScopes([row("decision_comment"), row("decision_dimension_value")]);
    expect([...scopes].sort()).toEqual(["decisions"]);
  });

  // A linked task is ready only while its decision is written, decided and not superseded — the
  // decision's row and its edges are where those three live — and the card draws the decision's title.
  it("a decision's row and its edges fold into tasks too (the linked tasks' readiness)", () => {
    expect([...foldScopes([row("decision")]).scopes].sort()).toEqual(["decisions", "tasks"]);
    expect([...foldScopes([row("decision_edge")]).scopes].sort()).toEqual(["decisions", "tasks"]);
  });

  it("a task ⇄ decision link affects both sides (the task's decision badge, the decision's linked tasks)", () => {
    const { scopes } = foldScopes([row("decision_task_link")]);
    expect([...scopes].sort()).toEqual(["decisions", "tasks"]);
  });

  it("attachments and projects each go to their own scope (without dragging the task list along)", () => {
    expect([...foldScopes([row("attachment")]).scopes]).toEqual(["attachments"]);
    expect([...foldScopes([row("project")]).scopes]).toEqual(["projects"]);
  });

  // The three tables this device keeps to itself. They are on the feed so a screen here hears them
  // change, and each is about a project — so that is the scope they fold to, rather than falling to the
  // full re-read an unknown dataset asks for.
  it("this device's own tables fold to the project they are about", () => {
    const { scopes, unknown } = foldScopes([
      row("binding_project_dir"),
      row("hook_optout"),
      row("harness_consent"),
    ]);
    expect(unknown).toBe(false);
    expect([...scopes]).toEqual(["projects"]);
  });

  // The notification tables. The CLI's `notify target-add`, `notify on` and `notify use` arrive only
  // through here, so each has to name the screen it moves — folded to nothing, the device's shelf and a
  // project's pane keep what they drew until "refresh" is pressed.
  it("the notification tables fold to the shelf of targets and to a project's notification pane", () => {
    expect([...foldScopes([row("notify_target")]).scopes]).toEqual(["notifyTargets"]);
    expect([...foldScopes([row("project_notify")]).scopes]).toEqual(["projectNotify"]);
    expect([...foldScopes([row("project_notify_event")]).scopes]).toEqual(["projectNotify"]);
    // A project choosing or dropping a target moves the count of projects the shelf shows beside it.
    expect([...foldScopes([row("project_notify_target")]).scopes].sort()).toEqual(["notifyTargets", "projectNotify"]);
    // A webhook or a password saved alone is written to `secret`, and the shelf says whether one is set.
    expect([...foldScopes([row("secret")]).scopes].sort()).toEqual(["notifyTargets", "viewer"]);
  });

  // A save from the CLI writes only the saved version's row. The running pane compares each run's
  // version with the newest saved one, so that row has to move the automations scope.
  it("a saved version of an automation folds into automations (the running pane reads the newest one)", () => {
    const { scopes, unknown } = foldScopes([row("automation_version")]);
    expect(unknown).toBe(false);
    expect([...scopes]).toEqual(["automations"]);
  });

  // A hold put on or taken off at the terminal moves which triggers are held back, and so when the
  // next one starts — what the sidebar's automations row says — so it moves the triggers listed.
  it("a hold of the triggers folds into automations (the triggers listed read it)", () => {
    const { scopes, unknown } = foldScopes([row("automation_trigger_hold")]);
    expect(unknown).toBe(false);
    expect([...scopes]).toEqual(["automations"]);
  });

  it("no changes means no scopes", () => {
    expect(foldScopes([])).toEqual({ scopes: new Set(), unknown: false });
  });

  it("a dataset with no receiver is not folded but sets unknown (dropping it silently would freeze the screen on stale data)", () => {
    const { scopes, unknown } = foldScopes([row("task"), row("some_new_table")]);
    expect(unknown).toBe(true);
    expect(scopes.size).toBe(0); // a partial scope set would pass itself off as the whole story.
  });
});

describe("touchesSnapshot — which scopes the snapshot is read from", () => {
  it("a run's own tables do not touch the snapshot", () => {
    const { scopes } = foldScopes([row("automation_run"), row("automation_run_task"), row("automation_run_step"), row("automation_run_value")]);
    expect(scopes).toEqual(new Set(["automationRuns"]));
    expect(touchesSnapshot(scopes)).toBe(false);
  });

  it("tasks, decisions and projects touch it, alone or mixed with the others", () => {
    expect(touchesSnapshot(new Set(["tasks"]))).toBe(true);
    expect(touchesSnapshot(new Set(["decisions"]))).toBe(true);
    expect(touchesSnapshot(new Set(["projects"]))).toBe(true);
    expect(touchesSnapshot(new Set(["automationRuns", "tasks"]))).toBe(true);
  });

  it("a scope it does not know touches the snapshot (a new scope re-reads until it is listed)", () => {
    expect(touchesSnapshot(new Set(["someNewScope"]))).toBe(true);
  });

  it("no scopes touch nothing", () => {
    expect(touchesSnapshot(new Set())).toBe(false);
  });
});

describe("drainChanges — draining everything past the cursor and folding into scopes", () => {
  beforeEach(() => {
    invoke.mockReset();
  });

  /** Puts us in the state right after reading the store: a position taken via `change_cursor`. */
  async function startAt(head: number): Promise<void> {
    invoke.mockResolvedValueOnce(head);
    await takeChangeCursor();
    invoke.mockReset();
  }

  it("reads only past the cursor, and the next wake-up continues from there (O(number of changes))", async () => {
    await startAt(10);
    invoke.mockResolvedValueOnce(page([row("task")], 12));
    expect(await drainChanges()).toEqual({ scopes: new Set(["tasks"]), gap: false });
    expect(invoke).toHaveBeenCalledWith("changes_since", { cursor: 10, limit: null });

    invoke.mockResolvedValueOnce(page([row("decision_comment")], 13));
    expect(await drainChanges()).toEqual({ scopes: new Set(["decisions"]), gap: false });
    expect(invoke).toHaveBeenLastCalledWith("changes_since", { cursor: 12, limit: null });
  });

  it("keeps pulling when a page is cut off, and unions the scopes across all pages", async () => {
    await startAt(0);
    invoke
      .mockResolvedValueOnce(page([row("task")], 1, true))
      .mockResolvedValueOnce(page([row("attachment")], 2));
    expect(await drainChanges()).toEqual({ scopes: new Set(["tasks", "attachments"]), gap: false });
    expect(invoke).toHaveBeenCalledTimes(2);
  });

  it("cursor expiry is a gap (an empty reply is not read as \"no changes\"); after the re-read it resumes from the returned head", async () => {
    await startAt(1);
    invoke.mockResolvedValueOnce(page([], 900, false, true));
    expect(await drainChanges()).toEqual({ scopes: new Set(), gap: true });

    invoke.mockResolvedValueOnce(page([row("task")], 901));
    await drainChanges();
    expect(invoke).toHaveBeenLastCalledWith("changes_since", { cursor: 900, limit: null });
  });

  it("an empty feed is an answer, not a gap: a commit the feed collects no row for touches nothing to re-read", async () => {
    await startAt(5);
    invoke.mockResolvedValueOnce(page([], 5));
    expect(await drainChanges()).toEqual({ scopes: new Set(), gap: false });
  });

  it("an unfoldable dataset yields a gap (do not partially invalidate and mistake it for \"reflected\")", async () => {
    await startAt(5);
    invoke.mockResolvedValueOnce(page([row("task"), row("some_new_table")], 7));
    expect(await drainChanges()).toEqual({ scopes: new Set(), gap: true });
  });

  it("gap when we have lost our position — but it retakes the position before re-reading, and returns to the feed on the next wake-up", async () => {
    invoke.mockRejectedValueOnce(new Error("no store"));
    await takeChangeCursor(); // the startup fetch failed, so there is no position.
    invoke.mockReset();

    invoke.mockResolvedValueOnce(30); // this wake-up is a gap, but it takes a position first.
    expect(await drainChanges()).toEqual({ scopes: new Set(), gap: true });
    expect(invoke).toHaveBeenCalledWith("change_cursor", undefined);

    invoke.mockReset();
    invoke.mockResolvedValueOnce(page([row("task")], 31));
    expect(await drainChanges()).toEqual({ scopes: new Set(["tasks"]), gap: false });
    expect(invoke).toHaveBeenLastCalledWith("changes_since", { cursor: 30, limit: null });
  });

  it("if the feed cannot be read it drops the position and gaps; that position is retaken on the next wake-up (no permanent gap)", async () => {
    await startAt(3);
    invoke.mockRejectedValueOnce(new Error("gone"));
    expect(await drainChanges()).toEqual({ scopes: new Set(), gap: true });

    invoke.mockReset();
    invoke.mockResolvedValueOnce(7); // the position is retaken, though this round is still a gap.
    expect(await drainChanges()).toEqual({ scopes: new Set(), gap: true });

    invoke.mockReset();
    invoke.mockResolvedValueOnce(page([row("task")], 8));
    expect(await drainChanges()).toEqual({ scopes: new Set(["tasks"]), gap: false });
  });

  it("still told there is more after twenty pages, it stops for a gap — a migration that rewrote over ten thousand rows is re-read whole — and the next wake-up reads on from the last page it took", async () => {
    await startAt(0);
    for (let n = 1; n <= 20; n++) invoke.mockResolvedValueOnce(page([row("task")], n * 500, true));
    expect(await drainChanges()).toEqual({ scopes: new Set(), gap: true });
    expect(invoke).toHaveBeenCalledTimes(20);

    invoke.mockReset();
    invoke.mockResolvedValueOnce(page([row("task")], 10_001));
    expect(await drainChanges()).toEqual({ scopes: new Set(["tasks"]), gap: false });
    expect(invoke).toHaveBeenLastCalledWith("changes_since", { cursor: 10_000, limit: null });
  });
});
