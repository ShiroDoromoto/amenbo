// The browser mock's answer to the calendar: the days asked for that hold a task, each with its total.
import { beforeAll, describe, expect, it } from "vitest";
import { fetchTaskDueDays } from "./reads";
import { loadSnapshot } from "./snapshot";

beforeAll(async () => {
  await loadSnapshot();
});

describe("the mock's days", () => {
  it("takes the days at both ends, and leaves out the days outside and the undated", async () => {
    const days = async (from: string, to: string) =>
      (await fetchTaskDueDays({ from, to })).map((d) => [d.day, d.total, d.first.length]);

    // One fixture is due on 2026-06-20; the others are due from the 22nd on, or have no day.
    expect(await days("2026-06-18", "2026-06-20")).toEqual([["2026-06-20", 1, 1]]);
    expect(await days("2026-06-20", "2026-06-21")).toEqual([["2026-06-20", 1, 1]]);
    expect(await days("2026-06-18", "2026-06-19")).toEqual([]);
  });
});
