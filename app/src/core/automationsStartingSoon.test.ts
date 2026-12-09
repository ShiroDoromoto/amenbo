// Which triggers the notice a minute before a start is drawn for (`AMB-D-1276`): one switched on,
// starting at a set time and held back by nothing but its time, whose start is within the minute.
import { describe, expect, it } from "vitest";
import { STARTS_SOON_MS, startingSoonTurn, triggersStartingSoon } from "./automations";
import type { AutomationTriggerListDto, AutomationTriggerRowDto } from "../bindings/bindings";

const tally = { on: 1, paused: 0, off: 0, pending: 0, metWhileHeld: 0 };
const now = new Date(2026, 11, 9, 10, 0).getTime();
const inSec = (s: number) => new Date(now + s * 1000).toISOString();

let id = 0;
function row(nextAt: string, over: Partial<AutomationTriggerRowDto> = {}, enabled = true): AutomationTriggerRowDto {
  id += 1;
  return {
    projectId: 1, projectName: "さくら", automationId: 1, automationName: "記事",
    trigger: { id, enabled, name: "記事の作業の起票", nextAt } as AutomationTriggerRowDto["trigger"],
    startsOnTime: true, held: { kind: "not_yet", nextAt }, pending: 0, atRunLimit: false, metWhileHeld: false,
    ...over,
  };
}
const list = (...rows: AutomationTriggerRowDto[]): AutomationTriggerListDto => ({ rows, projects: [], tally: { ...tally } });

describe("triggersStartingSoon", () => {
  it("is the triggers whose start is within the minute", () => {
    const soon = row(inSec(30));
    expect(triggersStartingSoon(list(soon, row(inSec(61))), now)).toEqual([soon]);
  });

  it("leaves out one whose start has gone by: the watch is about to make it", () => {
    expect(triggersStartingSoon(list(row(inSec(0)), row(inSec(-5))), now)).toEqual([]);
  });

  it("leaves out one on a condition, one switched off, and one held back by anything but its time", () => {
    const rows = [
      row(inSec(30), { startsOnTime: false }),
      row(inSec(30), {}, false),
      row(inSec(30), { held: { kind: "paused" } }),
      row(inSec(30), { held: { kind: "triggers_held", allProjects: true, until: null } }),
    ];
    expect(triggersStartingSoon(list(...rows), now)).toEqual([]);
  });

  it("takes one held back by nothing at all", () => {
    const free = row(inSec(30), { held: undefined });
    expect(triggersStartingSoon(list(free), now)).toEqual([free]);
  });
});

describe("startingSoonTurn", () => {
  it("is when the next start comes within the minute", () => {
    expect(startingSoonTurn(list(row(inSec(300)), row(inSec(120))), now)).toBe(now + 120_000 - STARTS_SOON_MS);
  });

  it("is when the start goes by, once it is within the minute", () => {
    expect(startingSoonTurn(list(row(inSec(30))), now)).toBe(now + 30_000);
  });

  it("is nothing where no trigger starts at a set time", () => {
    expect(startingSoonTurn(list(row(inSec(30), { startsOnTime: false })), now)).toBeNull();
  });
});
