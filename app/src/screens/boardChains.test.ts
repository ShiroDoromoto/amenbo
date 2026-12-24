// What a column does with tasks that wait on each other (`AMB-D-1295`): a line joins them, card to card,
// and the dot beside each says what the card's own chips say.
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { BlockedChips } from "../components/atoms";
import type { TaskCard } from "../mock/types";
import { chainLinks, chainStep } from "./boardChains";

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

/** The links of a column showing `ids`, from pairs of a task and the one it waits on. */
const links = (ids: number[], waits: [number, number][]) =>
  Object.fromEntries(chainLinks(ids, waits.map(([taskId, blockedById]) => ({ taskId, blockedById }))));

describe("chainLinks", () => {
  it("links nothing in a column without dependencies", () => {
    expect(links([3, 1, 2], [])).toEqual({});
    expect(links([], [])).toEqual({});
  });

  it("joins each chain from its first card to its last, and leaves the others alone", () => {
    expect(links([1, 2, 3, 4, 5, 9], [[2, 1], [3, 2], [5, 4]]))
      .toEqual({ 1: "first", 2: "middle", 3: "last", 4: "first", 5: "last" });
  });

  // 3 and 2 both wait on 1, and 4 on the two of them: no dependency joins 3 and 2 themselves.
  it("keeps a task that branches and joins again in one chain", () => {
    expect(links([1, 3, 2, 4], [[4, 2], [4, 3], [3, 1], [2, 1]]))
      .toEqual({ 1: "first", 3: "middle", 2: "middle", 4: "last" });
  });

  it("joins several tasks that wait on nothing to the one that waits on them all", () => {
    expect(links([8, 2, 1, 3], [[3, 1], [3, 2]])).toEqual({ 2: "first", 1: "middle", 3: "last" });
  });

  // The column shows its first cards, so what is not among them comes after the last.
  it("leaves the line running down from a card whose chain is cut below it", () => {
    expect(links([8, 1, 2], [[2, 1], [3, 2]])).toEqual({ 1: "first", 2: "middle" });
    expect(links([8, 1], [[2, 1]])).toEqual({ 1: "first" });
    expect(links([8, 1, 2], [[2, 1]])).toEqual({ 1: "first", 2: "last" });
  });

  // Every task waits on the first, and core names one of those past the last card.
  it("runs down past the last card from a task further up", () => {
    expect(links([1, 2, 3], [[2, 1], [3, 1], [4, 1]])).toEqual({ 1: "first", 2: "middle", 3: "middle" });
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
