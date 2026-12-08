// When the next start the sidebar says goes stale with nothing written: a hold running out, the start's
// own time going by, and the midnight that turns its day into today.
import { describe, expect, it } from "vitest";
import { nextTriggerTurn } from "./automations";
import type { AutomationTriggerListDto } from "../bindings/bindings";

const tally = { on: 1, paused: 0, off: 0, pending: 0, metWhileHeld: 0 };
const now = new Date(2026, 11, 9, 10, 0).getTime();
const at = (h: number, m = 0, day = 9) => new Date(2026, 11, day, h, m).toISOString();

function list(over: Partial<AutomationTriggerListDto> = {}): AutomationTriggerListDto {
  return { rows: [], projects: [], tally: { ...tally }, ...over };
}

describe("nextTriggerTurn", () => {
  it("is nothing where no start is ahead and no hold runs out", () => {
    expect(nextTriggerTurn(list(), now)).toBeNull();
  });

  it("is the next start where it comes before midnight", () => {
    expect(nextTriggerTurn(list({ tally: { ...tally, nextStartAt: at(13, 32) } }), now)).toBe(Date.parse(at(13, 32)));
  });

  it("is midnight where the next start is a later day's, so its day is said as today from then", () => {
    const turn = nextTriggerTurn(list({ tally: { ...tally, nextStartAt: at(9, 0, 11) } }), now);
    expect(turn).toBe(new Date(2026, 11, 10).getTime());
  });

  it("is the soonest hold running out, of every project or of one", () => {
    const hold = (until: string, projectId?: number) => ({ projectId, heldAt: at(9), until });
    const held = list({
      allProjectsHold: hold(at(12)),
      projects: [{ projectId: 1, projectName: "Alice", hold: hold(at(11), 1), tally: { ...tally } }],
    });
    expect(nextTriggerTurn(held, now)).toBe(Date.parse(at(11)));
  });

  it("leaves out what has gone by: the watch is about to act on it, and that act is written", () => {
    expect(nextTriggerTurn(list({ allProjectsHold: { heldAt: at(8), until: at(9) } }), now)).toBeNull();
  });
});
