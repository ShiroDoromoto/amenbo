// The browser mock's reading of a span of days, the token the calendar asks for its month with. Left unread it
// would match every task, and the calendar, which places a task by its own day, would look right all the same.
import { beforeAll, describe, expect, it } from "vitest";
import { scheduleDay } from "./calendar";
import { fetchTaskPage } from "./reads";
import { loadSnapshot } from "./snapshot";

beforeAll(async () => {
  await loadSnapshot();
});

describe("the mock's `due:<from>..<to>`", () => {
  it("takes the days at both ends, and leaves out the days outside and the undated", async () => {
    const dues = async (filter: string) =>
      (await fetchTaskPage({ filter })).tasks.map((t) => t.due && scheduleDay(t.due));

    // One fixture is due on 2026-06-20; the others are due from the 22nd on, or have no day.
    expect(await dues("due:2026-06-18..2026-06-20")).toEqual(["2026-06-20"]);
    expect(await dues("due:2026-06-20..2026-06-21")).toEqual(["2026-06-20"]);
    expect(await dues("due:2026-06-18..2026-06-19")).toEqual([]);
  });
});
