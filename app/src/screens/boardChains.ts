// How the board draws the tasks of one column that wait on each other: next to one another, blockers first,
// joined by a line in the margin left of the cards (`AMB-D-1295`).
//
// Only what the column holds counts. A blocker in another column joins nothing — the card still says it is
// waiting, through its own chips (`BlockedChips`). While a filter or a search is on, the board does not chain its
// columns at all.
//
// It lives apart from BoardScreen so the order and the line can be read and tested without a board around them.
import type { TaskCard } from "../mock/types";

/** Which way the line leaves a card's dot: down from the first of a chain, both ways between, up from the last. */
export type ChainLink = "first" | "middle" | "last";

export type ChainedColumn = {
  cards: TaskCard[];
  /** The link of each card that is part of a chain, by task id. A card on its own is not in the map. */
  links: Map<number, ChainLink>;
};

/**
 * The column with its chains gathered. `ranked` comes in the order the column would have without them, and that
 * order decides everything a dependency does not: a chain stands where its first task ranked, and where several
 * tasks could come next — or first — the higher-ranked one does. A card on its own is a chain of one.
 *
 * Core refuses a dependency that would close a cycle. Were one to arrive anyway, its highest-ranked task is taken
 * as the way in, so every card is still drawn exactly once.
 */
export function chainColumn(ranked: TaskCard[]): ChainedColumn {
  const rankOf = new Map(ranked.map((task, rank) => [Number(task.id), rank]));
  // Both directions of every dependency inside the column, by rank.
  const blockers = ranked.map((task, rank) => {
    const inColumn = new Set<number>();
    for (const b of task.blockedBy ?? []) {
      const r = rankOf.get(Number(b.id));
      if (r !== undefined && r !== rank) inColumn.add(r);
    }
    return inColumn;
  });
  const followers: number[][] = ranked.map(() => []);
  blockers.forEach((ranks, rank) => ranks.forEach((b) => followers[b].push(rank)));

  const chains = connected(blockers, followers).map((members) => blockersFirst(members, blockers, followers));
  chains.sort((a, b) => a[0] - b[0]);

  const links = new Map<number, ChainLink>();
  for (const chain of chains) {
    if (chain.length === 1) continue;
    chain.forEach((rank, i) => {
      links.set(Number(ranked[rank].id), i === 0 ? "first" : i === chain.length - 1 ? "last" : "middle");
    });
  }
  return { cards: chains.flat().map((rank) => ranked[rank]), links };
}

// The groups of ranks joined by dependencies, each in ascending rank.
function connected(blockers: Set<number>[], followers: number[][]): number[][] {
  const seen = new Set<number>();
  const groups: number[][] = [];
  for (let start = 0; start < blockers.length; start++) {
    if (seen.has(start)) continue;
    seen.add(start);
    const group = [start];
    // The group grows while it is walked: each member brings in its own neighbours.
    for (const rank of group) {
      for (const next of [...blockers[rank], ...followers[rank]]) {
        if (seen.has(next)) continue;
        seen.add(next);
        group.push(next);
      }
    }
    groups.push(group.sort((a, b) => a - b));
  }
  return groups;
}

// One group with every task after the ones it waits on, and the highest-ranked first among those free to go.
function blockersFirst(members: number[], blockers: Set<number>[], followers: number[][]): number[] {
  const waitingOn = new Map(members.map((rank) => [rank, blockers[rank].size]));
  const free = new Set(members.filter((rank) => blockers[rank].size === 0));
  const placed = new Set<number>();
  while (placed.size < members.length) {
    const next = free.size > 0 ? Math.min(...free) : members.find((rank) => !placed.has(rank))!;
    free.delete(next);
    placed.add(next);
    for (const f of followers[next]) {
      const left = waitingOn.get(f)! - 1;
      waitingOn.set(f, left);
      if (left === 0 && !placed.has(f)) free.add(f);
    }
  }
  return [...placed];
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
