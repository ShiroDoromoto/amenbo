// What a column does with tasks that wait on each other (`AMB-D-1295`): they stand together, blockers first,
// and the dot beside each says what the card's own chips say.
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { BlockedChips } from "../components/atoms";
import type { TaskCard } from "../mock/types";
import { chainColumn, chainStep } from "./boardChains";

function card(id: number, blockedBy: number[] = [], over: Partial<TaskCard> = {}): TaskCard {
  return {
    id, title: `t${id}`, ref: `#${id}`, notes: "", projectId: null, status: "todo",
    assignee: null, roleId: null, priority: null, due: null, completedAt: null,
    comments: 0, ready: blockedBy.length === 0, blockedBy: blockedBy.map((b) => ({ id: b, name: `t${b}`, status: "todo" as const })),
    placement: null, createdBy: null, linkedDecisions: [], blockedByDecisions: [], waitingOnValues: [], dimensionValues: [],
    start: null, notStartedUntil: null, draft: false,
    createdAt: "2026-06-01T09:00:00Z", updatedAt: "2026-06-01T09:00:00Z",
    ...over,
  };
}

const order = (cards: TaskCard[]) => chainColumn(cards).cards.map((c) => c.id);
const links = (cards: TaskCard[]) => Object.fromEntries(chainColumn(cards).links);

describe("chainColumn", () => {
  it("leaves a column without dependencies as it was, with nothing linked", () => {
    const cards = [card(3), card(1), card(2)];
    expect(order(cards)).toEqual([3, 1, 2]);
    expect(links(cards)).toEqual({});
  });

  it("gathers each chain blockers first, where its first task ranked", () => {
    const cards = [card(1), card(4), card(9), card(3, [2]), card(2, [1]), card(5, [4])];
    expect(order(cards)).toEqual([1, 2, 3, 4, 5, 9]);
    expect(links(cards)).toEqual({ 1: "first", 2: "middle", 3: "last", 4: "first", 5: "last" });
  });

  // The waiting task ranks above the one it waits on: the chain goes by its first task, not its highest.
  it("places a chain by its first task even when a later one ranked higher", () => {
    expect(order([card(2, [1]), card(7), card(1)])).toEqual([7, 1, 2]);
  });

  it("keeps a task that branches and joins again in one chain", () => {
    const cards = [card(1), card(4, [2, 3]), card(3, [1]), card(2, [1])];
    expect(order(cards)).toEqual([1, 3, 2, 4]);
    expect(links(cards)).toEqual({ 1: "first", 3: "middle", 2: "middle", 4: "last" });
  });

  it("starts a chain with several possible first tasks at the highest-ranked", () => {
    expect(order([card(8), card(2), card(1), card(3, [1, 2])])).toEqual([8, 2, 1, 3]);
  });

  // In another column, or hidden by a filter: either way the column does not hold it.
  it("joins nothing through a blocker the column does not hold", () => {
    expect(links([card(1), card(3, [2])])).toEqual({});
    expect(links([card(3, [99]), card(4, [3])])).toEqual({ 3: "first", 4: "last" });
  });

  it("still draws every card once when the dependencies form a cycle", () => {
    expect(order([card(1, [3]), card(2, [1]), card(3, [2]), card(4, [4])])).toEqual([1, 2, 3, 4]);
  });

  // The column is cut after it is ordered, so the last card shown must still know its chain goes on.
  it("leaves the line running down from a card whose chain is cut below it", () => {
    const { cards, links: all } = chainColumn([card(1), card(2, [1]), card(3, [2])]);
    const lastShown = cards.slice(0, 2)[1];
    expect(all.get(Number(lastShown.id))).toBe("middle");
  });
});

describe("chainStep", () => {
  it("is ready for a card that can be picked up", () => {
    expect(chainStep(card(1))).toBe("ready");
  });

  it("puts a reason somebody has to clear above one that clears by itself", () => {
    expect(chainStep(card(1, [2], { draft: true }))).toBe("stop");
    expect(chainStep(card(1, [], { ready: false, notStartedUntil: { kind: "day", day: "2026-12-24" } }))).toBe("heed");
  });

  it.each<[string, Partial<TaskCard>]>([
    ["an unfinished blocker", { blockedBy: [{ id: 2, name: "b", status: "todo" }] }],
    ["an unsettled decision", { blockedByDecisions: [{ id: 1, name: "d", ref: "AMB-D-1" }] }],
    ["a value not closed", { waitingOnValues: [{ dimensionId: 1, axis: "a", value: "v" }] }],
    ["a start still ahead", { notStartedUntil: { kind: "day", day: "2026-12-24" } }],
    ["an unfinished creation", { draft: true }],
  ])("draws %s on the step its chip has", (_reason, over) => {
    const task = card(1, [], { ready: false, ...over });
    expect(renderToStaticMarkup(createElement(BlockedChips, { task }))).toContain(`step-${chainStep(task)}`);
  });
});
