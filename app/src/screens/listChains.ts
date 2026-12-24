// How the list view joins the tasks that wait on each other: a line in the margin left of the rows, from each task
// down to the ones that wait on it, branching and joining again.
//
// Core puts the rows in order, every task below the ones it waits on, and this only says where the lines run
// between them. It is worked out for one page at a time, so one line may stand in another lane on the next page.
import type { TaskDependencyEndsDto } from "../bindings/bindings";
import type { TaskCard } from "../mock/types";
import { chainStep } from "./boardChains";

/** How many lines run side by side at most. Those past it are counted ({@link RowLines.hidden}), not drawn. */
export const MAX_LANES = 5;

/** A line between the middle of one row and the middle of the next, by the lane it leaves and the one it reaches. */
export type LaneLink = { from: number; to: number };

export type RowLines = {
  /** The lane the row's dot is in. It is one past the last where lines run in every lane. */
  dot: number;
  /** The lines coming from the row above, or from the page before. */
  up: LaneLink[];
  /** The lines going on to the row below, or to the page after. */
  down: LaneLink[];
  /** How many lines touch or pass this row without being drawn. */
  hidden: number;
};

/**
 * The lines of one page, row by row, for the tasks `ids` in the order they are shown.
 *
 * A lane is held for one waiting task, from the first task above that it waits on down to its own row, so lines
 * that lead to the same task join. The nearest of the tasks waiting on a row goes on in that row's lane, and the
 * others branch off to the leftmost free ones.
 *
 * An end that is not on the page is on an earlier page where it is waited on, and on a later one where it waits.
 */
export function listLines(ids: number[], dependencies: readonly TaskDependencyEndsDto[]): RowLines[] {
  const end = ids.length;
  const rowOf = new Map(ids.map((id, row) => [id, row]));
  const rowOfWaiting = (id: number) => rowOf.get(id) ?? end;

  // The tasks that wait on each row, and those that wait on an earlier page, each named once.
  const fromAbove = new Set<number>();
  const waiting = ids.map(() => new Set<number>());
  for (const { taskId, blockedById } of dependencies) {
    const from = rowOf.get(blockedById) ?? -1;
    const to = rowOfWaiting(taskId);
    if (from >= to || (from === -1 && to === end)) continue;
    (from === -1 ? fromAbove : waiting[from]).add(taskId);
  }
  const nearestFirst = (tasks: Set<number>) => [...tasks].sort((a, b) => rowOfWaiting(a) - rowOfWaiting(b));

  /** The task each lane is held for. */
  const lanes: (number | null)[] = Array(MAX_LANES).fill(null);
  /** The lane held for a task, taking one if there is none yet: `own` where it is free. -1 when all are held. */
  const laneFor = (id: number, own: number) => {
    const held = lanes.indexOf(id);
    if (held !== -1) return held;
    const lane = lanes[own] === null ? own : lanes.indexOf(null);
    if (lane !== -1) lanes[lane] = id;
    return lane;
  };
  const hidden: number[] = Array(end).fill(0);
  const hide = (from: number, id: number) => {
    for (let row = from; row <= Math.min(rowOfWaiting(id), end - 1); row++) hidden[row]++;
  };

  let up: LaneLink[] = [];
  for (const id of nearestFirst(fromAbove)) {
    const lane = laneFor(id, 0);
    if (lane === -1) hide(0, id);
    else up.push({ from: lane, to: lane });
  }
  return ids.map((id, row) => {
    const reached = lanes.indexOf(id);
    if (reached !== -1) lanes[reached] = null;
    const free = lanes.indexOf(null);
    const dot = reached !== -1 ? reached : free !== -1 ? free : MAX_LANES;

    const down = lanes.flatMap((held, lane) => (held === null ? [] : [{ from: lane, to: lane }]));
    for (const next of nearestFirst(waiting[row])) {
      const lane = laneFor(next, dot);
      if (lane === -1) hide(row, next);
      else down.push({ from: dot, to: lane });
    }
    const lines = { dot, up, down };
    up = down;
    return lines;
  }).map((lines, row) => ({ ...lines, hidden: hidden[row] }));
}

/**
 * The step a row's dot is drawn on. A task that is open and not in progress takes its card's (`chainStep`), except
 * that one a person marked as blocked is never drawn as ready: somebody has to act before it moves.
 */
export function listStep(task: TaskCard): "ready" | "stop" | "heed" | "progress" | "done" | "rejected" {
  switch (task.status) {
    case "in_progress": return "progress";
    case "done": return "done";
    case "rejected": return "rejected";
    case "blocked": return "stop";
    default: return chainStep(task);
  }
}
