// How the board draws the tasks of one column that wait on each other: next to one another, blockers first,
// joined by a line in the margin left of the cards (`AMB-D-1295`).
//
// Only what the column holds counts. A blocker in another column joins nothing — the card still says it is
// waiting, through its own chips (`BlockedChips`). While a filter or a search is on, the board does not chain its
// columns at all.
//
// Core puts the cards in order, and this only says where the line runs between them. It lives apart from
// BoardScreen so that can be read and tested without a board around it.
import type { TaskDependencyEndsDto } from "../bindings/bindings";
import type { TaskCard } from "../mock/types";

/** Which way the line leaves a card's dot: down from the first of a chain, both ways between, up from the last. */
export type ChainLink = "first" | "middle" | "last";

/**
 * How each card of a column is joined to its neighbours, by task id, for the tasks `ids` in the order they are
 * shown. A card on its own is not in the map.
 *
 * Core puts the tasks that wait on each other together, blockers first, with nothing else in between. So two
 * neighbours belong to one chain exactly where some dependency reaches across the gap between them. The column
 * holds its first cards, so an end that is not among `ids` stands below the last of them: a chain cut there runs
 * on down from the last card.
 */
export function chainLinks(ids: number[], dependencies: readonly TaskDependencyEndsDto[]): Map<number, ChainLink> {
  const rowOf = new Map(ids.map((id, row) => [id, row]));
  /** Whether the line runs from each row down to the next, or past the last one. */
  const down: boolean[] = ids.map(() => false);
  for (const { taskId, blockedById } of dependencies) {
    const ends = [taskId, blockedById].map((id) => rowOf.get(id) ?? ids.length);
    down.fill(true, Math.min(...ends), Math.max(...ends));
  }
  const links = new Map<number, ChainLink>();
  ids.forEach((id, row) => {
    const up = row > 0 && down[row - 1];
    if (up || down[row]) links.set(id, !up ? "first" : down[row] ? "middle" : "last");
  });
  return links;
}

/**
 * The step a card's dot is drawn on, matching the chips on the card (`BlockedChips`): `stop` where somebody has to
 * act first — an unfinished blocker, an unsettled decision, a value not closed — and `heed` where only a start day
 * or an unfinished creation holds it. A card with reasons of both kinds is drawn as `stop`.
 */
export function chainStep(task: TaskCard): "ready" | "stop" | "heed" {
  if (task.ready) return "ready";
  const stopped = [task.blockedBy, task.blockedByDecisions, task.waitingOnValues].some((r) => (r ?? []).length > 0);
  return stopped ? "stop" : "heed";
}
