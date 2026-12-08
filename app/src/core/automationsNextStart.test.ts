// When the next start the sidebar says goes stale with nothing written: a hold running out, the start's
// own time going by, and the midnight that turns its day into today. And when each role's triggers next
// start it, as a run's pane says on its bar.
import { describe, expect, it } from "vitest";
import { nextStartsByRole, nextTriggerTurn } from "./automations";
import type { AutomationTriggerListDto, AutomationTriggerRowDto } from "../bindings/bindings";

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

describe("nextStartsByRole", () => {
  /** A trigger of the automation 3 aimed at the role `roleId`, switched on and starting on time. */
  const row = (roleId: number | undefined, nextAt: string, over: Partial<AutomationTriggerRowDto> = {}): AutomationTriggerRowDto => ({
    projectId: 1, projectName: "Alice", automationId: 3, automationName: "Nightly", roleId,
    trigger: { id: 1, enabled: true, name: "Every hour", when: { kind: "every", minutes: 60 }, task: { kind: "asked" }, values: [], nextAt },
    startsOnTime: true, pending: 0, atRunLimit: false, metWhileHeld: false, ...over,
  } as AutomationTriggerRowDto);

  it("is each role's soonest start of the automation asked for, and nothing outside the app", () => {
    const got = nextStartsByRole(list({
      rows: [row(12, at(15)), row(12, at(13, 32)), row(13, at(9, 0, 11)), row(12, at(11), { automationId: 4 }), row(undefined, at(11))],
    }), 3);
    expect([...got]).toEqual([[12, at(13, 32)], [13, at(9, 0, 11)]]);
    expect(nextStartsByRole(null, 3).size).toBe(0);
    expect(nextStartsByRole(list({ rows: [row(12, at(13))] }), null).size).toBe(0);
  });

  it("counts a trigger held back by its time alone, and none switched off, started by a condition or held back by more", () => {
    const got = nextStartsByRole(list({
      rows: [
        row(12, at(13), { held: { kind: "not_yet", nextAt: at(13) } }),
        row(13, at(11), { trigger: { ...row(13, at(11)).trigger, enabled: false }, held: { kind: "disabled" } }),
        row(14, at(11), { startsOnTime: false }),
        row(15, at(11), { held: { kind: "paused" } }),
        row(16, at(11), { held: { kind: "triggers_held", allProjects: true, until: null } }),
      ],
    }), 3);
    expect([...got]).toEqual([[12, at(13)]]);
  });
});
