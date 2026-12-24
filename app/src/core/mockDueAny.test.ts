// The browser mock's reading of `due:any`, the token the timeline asks for its rows with. Left unread it would
// match the undated too, and the pager would count tasks the timeline has no row for.
import { beforeAll, describe, expect, it } from "vitest";
import { fetchTaskPage } from "./reads";
import { loadSnapshot } from "./snapshot";

beforeAll(async () => {
  await loadSnapshot();
});

describe("the mock's `due:any`", () => {
  it("takes the dated and leaves the undated to `due:none`", async () => {
    const [all, dated, undated] = await Promise.all(
      ["", "due:any", "due:none"].map((filter) => fetchTaskPage({ filter })),
    );
    expect(dated.tasks.length).toBeGreaterThan(0);
    expect(dated.tasks.every((t) => t.due)).toBe(true);
    expect(undated.tasks.every((t) => !t.due)).toBe(true);
    expect(dated.totalMatched + undated.totalMatched).toBe(all.totalMatched);
  });
});
