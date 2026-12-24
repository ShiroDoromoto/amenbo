// Where the lines of the list run: which lane each task's dot is in, and what leaves and reaches every row.
import { describe, expect, it } from "vitest";
import type { Status, TaskCard } from "../mock/types";
import { listLines, listStep, MAX_LANES } from "./listChains";
import { linesWidth } from "./ListRowLines";

/** Dependencies written as pairs, the task and the one it waits on. */
const waits = (...pairs: [number, number][]) => pairs.map(([taskId, blockedById]) => ({ taskId, blockedById }));
/** Each row as its dot's lane, and the links going down from it. */
const drawn = (ids: number[], pairs: [number, number][]) =>
  listLines(ids, waits(...pairs)).map(({ dot, down }) => [dot, down.map((l) => `${l.from}>${l.to}`).sort().join(" ")]);

describe("listLines", () => {
  it("puts a dot in the first lane and draws nothing where no task waits", () => {
    expect(listLines([3, 2, 1], [])).toEqual([3, 2, 1].map(() => ({ dot: 0, up: [], down: [], hidden: 0 })));
    expect(listLines([], [])).toEqual([]);
  });

  // The nearest of the two goes straight down, the other branches off and joins again on the way to the last.
  it("branches off to the next lane and joins again", () => {
    expect(drawn([1, 2, 3, 4, 5], [[2, 1], [3, 1], [4, 2], [4, 3]])).toEqual([
      [0, "0>0 0>1"],
      [0, "0>0 1>1"],
      [1, "0>0 1>0"],
      [0, ""],
      [0, ""],
    ]);
  });

  it("gives a second task with nothing above it a lane of its own", () => {
    expect(drawn([1, 2, 3], [[3, 1], [3, 2]])).toEqual([[0, "0>0"], [1, "0>0 1>0"], [0, ""]]);
  });

  it("reaches each row with what left the one above", () => {
    const rows = listLines([1, 2, 3, 4], waits([2, 1], [3, 1], [4, 2], [4, 3]));
    rows.slice(1).forEach((row, i) => expect(row.up).toEqual(rows[i].down));
  });

  it("runs to the end of the page for a task on a later one, and from its top for one waited on earlier", () => {
    const first = listLines([1, 2], waits([2, 1], [3, 2]));
    expect(first[1].down).toEqual([{ from: 0, to: 0 }]);
    const second = listLines([3, 4], waits([3, 2]));
    expect(second.map((row) => [row.dot, row.up.length, row.down.length])).toEqual([[0, 1, 0], [0, 0, 0]]);
  });

  it("draws five lines side by side at most, and counts the rest on every row they touch or pass", () => {
    const ids = [1, 2, 3, 4, 5, 6, 7, 8, 9];
    const rows = listLines(ids, waits(...[2, 3, 4, 5, 6, 7, 8].map((id): [number, number] => [id, 1])));
    for (const row of rows) expect(new Set(row.down.map((l) => l.to)).size).toBeLessThanOrEqual(MAX_LANES);
    expect(rows[0].down.length).toBe(MAX_LANES);
    expect(rows.map((row) => row.hidden)).toEqual([2, 2, 2, 2, 2, 2, 2, 1, 0]);
  });

  it("puts a dot past the last lane where lines run in all of them, with no line from it", () => {
    const off = [101, 102, 103, 104, 105].map((id): [number, number] => [id, 1]);
    const rows = listLines([1, 2], waits(...off, [106, 2]));
    expect(rows[1]).toMatchObject({ dot: MAX_LANES, hidden: 1 });
    expect(rows[1].down.some((l) => l.from === MAX_LANES)).toBe(false);
  });

  it("draws nothing for a dependency that would run upwards", () => {
    expect(drawn([1, 2], [[1, 2]])).toEqual([[0, ""], [0, ""]]);
  });
});

describe("linesWidth", () => {
  it("is the same for one lane as for two, and grows past that", () => {
    const none = linesWidth(listLines([1, 2], []));
    expect(linesWidth(listLines([1, 2, 3], waits([2, 1], [3, 1])))).toBe(none);
    expect(linesWidth(listLines([1, 2, 3, 4], waits([2, 1], [3, 1], [4, 1])))).toBeGreaterThan(none);
    expect(linesWidth([])).toBe(none);
  });
});

describe("listStep", () => {
  const task = (status: Status, over: Partial<TaskCard> = {}) =>
    ({ status, ready: true, blockedBy: [], blockedByDecisions: [], waitingOnValues: [], ...over }) as unknown as TaskCard;
  const waiting = { ready: false, blockedBy: [{ id: 1, name: "t1", status: "todo" as const }] };

  it("says the status where that settles it, and what holds the task where it does not", () => {
    expect(listStep(task("todo"))).toBe("ready");
    expect(listStep(task("todo", waiting))).toBe("stop");
    expect(listStep(task("todo", { ready: false }))).toBe("heed");
    expect(listStep(task("in_progress", waiting))).toBe("progress");
    expect(listStep(task("blocked"))).toBe("stop");
    expect(listStep(task("done"))).toBe("done");
    expect(listStep(task("rejected"))).toBe("rejected");
  });
});
