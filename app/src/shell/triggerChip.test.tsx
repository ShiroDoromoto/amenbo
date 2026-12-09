// @vitest-environment jsdom
// What starts on its own in every project, on the workspace's bar (`AMB-D-1275`). Only the writes are
// stubbed; the list is handed in as core would answer it.
//
// What these guard: **the chip says how many triggers are on and when the next starts** — core's
// tally, not a count of its own — and leaves the time out where none starts on time; **it draws
// nothing** with nothing on and nothing held; **its menu holds every project's triggers** for the span
// pressed, the hour saying when it ends, and **opens the "triggers" tab on every project**; Escape and
// a press elsewhere close the menu; **while every project's are held, it says so and until when** — a
// time, or until resumed — and is not pressed; and a write refused is said beside it.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AutomationTriggerListDto } from "../bindings/bindings";

const hoisted = vi.hoisted(() => ({
  /** Every write asked for, in order. */
  wrote: [] as string[],
  /** A write to refuse, with this sentence. */
  refuse: null as string | null,
}));

vi.mock("../core/automations", () => ({
  useTriggerTurn: () => {},
  holdTriggers: async (project: number | null, span: string) => {
    if (hoisted.refuse !== null) throw new Error(hoisted.refuse);
    hoisted.wrote.push(`hold ${project} ${span}`);
  },
}));

import { t, tf } from "../core/i18n";
import { formatTimeOfDay, nextAtShort } from "../core/i18n/format";
import { RefNavProvider } from "../core/refNav";
import { untilWords } from "./triggerWords";
import { TriggerChip } from "./TriggerChip";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
let opened: (number | null)[];

const NEXT = (() => {
  const now = new Date();
  return new Date(now.getFullYear(), now.getMonth(), now.getDate(), 23, 59).toISOString();
})();

function list(over: Partial<AutomationTriggerListDto["tally"]> = {}, rest: Partial<AutomationTriggerListDto> = {}): AutomationTriggerListDto {
  const tally = { on: 3, paused: 0, off: 1, pending: 0, metWhileHeld: 0, nextStartAt: NEXT, ...over };
  return { rows: [], projects: [], tally, ...rest };
}

function draw(answer: AutomationTriggerListDto | null) {
  act(() => {
    root.render(
      createElement(RefNavProvider, {
        value: { openTriggers: (project: number | null) => { opened.push(project); } },
        children: createElement(TriggerChip, { list: answer }),
      }),
    );
  });
}

const chip = () => container.querySelector<HTMLButtonElement>(".trigchip");
const menu = () => container.querySelector<HTMLElement>("[role=menu]");
const items = () => [...container.querySelectorAll<HTMLButtonElement>("[role=menuitem]")];

async function press(el: HTMLElement) {
  await act(async () => {
    el.click();
  });
}

beforeEach(() => {
  hoisted.wrote = [];
  hoisted.refuse = null;
  opened = [];
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("the bar's chip of what starts on its own", () => {
  it("says how many triggers are on and when the next starts", () => {
    draw(list());
    expect(chip()!.textContent).toBe(tf("auto.trig.chipNext", { n: 3, at: nextAtShort(NEXT) }));
    expect(chip()!.querySelector(".trigchip__dot")).not.toBeNull();
    expect(menu()).toBeNull();
  });

  it("leaves the time out where none starts on time", () => {
    draw(list({ nextStartAt: undefined }));
    expect(chip()!.textContent).toBe(tf("auto.trig.chip", { n: 3 }));
  });

  it("draws nothing with nothing on and nothing held, or before the list is read", () => {
    draw(list({ on: 0, nextStartAt: undefined }));
    expect(container.innerHTML).toBe("");
    draw(null);
    expect(container.innerHTML).toBe("");
  });

  it("opens the menu: its head, what holding does, the three spans and the list", async () => {
    draw(list());
    await press(chip()!);
    expect(chip()!.getAttribute("aria-expanded")).toBe("true");
    expect(menu()!.querySelector(".trigchip__head")!.textContent).toBe(t("auto.trig.holdEvery"));
    expect(menu()!.querySelector(".trigchip__lead")!.textContent).toBe(t("auto.trig.holdEveryLead"));
    const words = items().map((one) => one.textContent);
    expect(words.slice(1)).toEqual([t("auto.trig.forToday"), t("auto.trig.untilIResume"), t("auto.trig.openList")]);
    // The hour says when it ends, an hour from the press; the clock may turn a minute while drawing.
    const ends = [0, 60_000].map((late) => tf("auto.trig.forHourUntil", { at: formatTimeOfDay(new Date(Date.now() + 3_600_000 - late)) }));
    expect(ends).toContain(words[0]);
  });

  it("holds every project's triggers for the span pressed", async () => {
    draw(list());
    for (const [nth, span] of [[0, "hour"], [1, "today"], [2, "untilResumed"]] as const) {
      await press(chip()!);
      await press(items()[nth]);
      expect(menu()).toBeNull();
      expect(hoisted.wrote[hoisted.wrote.length - 1]).toBe(`hold null ${span}`);
    }
  });

  it("opens the triggers tab on every project", async () => {
    draw(list());
    await press(chip()!);
    await press(items()[3]);
    expect(opened).toEqual([null]);
    expect(menu()).toBeNull();
  });

  it("opens with the first span chosen, and the arrow keys move between the items", async () => {
    draw(list());
    await press(chip()!);
    expect(document.activeElement).toBe(items()[0]);
    const key = (k: string) =>
      act(() => {
        window.dispatchEvent(new KeyboardEvent("keydown", { key: k }));
      });
    key("ArrowDown");
    expect(document.activeElement).toBe(items()[1]);
    key("ArrowUp");
    key("ArrowUp");
    expect(document.activeElement).toBe(items()[items().length - 1]);
    key("Home");
    expect(document.activeElement).toBe(items()[0]);
  });

  it("closes the menu on Escape and on a press elsewhere", async () => {
    draw(list());
    await press(chip()!);
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    });
    expect(menu()).toBeNull();
    await press(chip()!);
    act(() => {
      document.body.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    });
    expect(menu()).toBeNull();
    expect(hoisted.wrote).toEqual([]);
  });

  it("says every project's triggers are held, until when, and is not pressed", async () => {
    const until = new Date(Date.now() + 3_600_000).toISOString();
    draw(list({ on: 0, nextStartAt: undefined }, { allProjectsHold: { heldAt: NEXT, until } }));
    const held = container.querySelector<HTMLElement>(".trigchip--held")!;
    expect(held.tagName).toBe("SPAN");
    expect(held.querySelector(".trigchip__pause")!.textContent).toBe("❚❚");
    expect(held.textContent).toBe(`❚❚${tf("auto.trig.chipHeld", { until: untilWords(until, new Date()) })}`);
    expect(held.textContent).toContain(formatTimeOfDay(new Date(until)));
    expect(chip()!.querySelector(".trigchip__dot")).toBeNull();
    await press(held);
    expect(menu()).toBeNull();
    expect(hoisted.wrote).toEqual([]);
  });

  it("says a hold with no end lasts until resumed", () => {
    draw(list({ on: 0, nextStartAt: undefined }, { allProjectsHold: { heldAt: NEXT } }));
    expect(chip()!.textContent).toBe(`❚❚${tf("auto.trig.chipHeld", { until: t("auto.trig.untilResumed") })}`);
  });

  it("says a refused hold beside the chip", async () => {
    hoisted.refuse = "the store is locked";
    draw(list());
    await press(chip()!);
    await press(items()[1]);
    expect(container.querySelector("[role=alert]")!.textContent).toContain("the store is locked");
  });
});
