// @vitest-environment jsdom
// The band under the workspace's bar while every project's triggers are held (`AMB-D-1275`). Only the
// write is stubbed; the list is handed in as core would answer it.
//
// What these guard: **it draws nothing unless every project's triggers are held**; **it says until
// when** — a time, or until resumed — **how many triggers had their condition met while held**, as
// core counted them, and what resuming does; **"resume now" resumes every project's triggers**; and a
// refused resume is said in the band.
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
  resumeTriggers: async (project: number | null) => {
    if (hoisted.refuse !== null) throw new Error(hoisted.refuse);
    hoisted.wrote.push(`resume ${project}`);
  },
}));

import { t, tf } from "../core/i18n";
import { formatTimeOfDay } from "../core/i18n/format";
import { TriggerHoldBanner } from "./TriggerHoldBanner";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

const HELD_AT = new Date().toISOString();

function list(metWhileHeld: number, hold: AutomationTriggerListDto["allProjectsHold"]): AutomationTriggerListDto {
  const tally = { on: 3, paused: 0, off: 1, pending: 0, metWhileHeld };
  return { rows: [], projects: [], tally, allProjectsHold: hold };
}

function draw(answer: AutomationTriggerListDto | null) {
  act(() => {
    root.render(createElement(TriggerHoldBanner, { list: answer }));
  });
}

const band = () => container.querySelector<HTMLElement>("[role=status]");
const resume = () => container.querySelector<HTMLButtonElement>(".trighold__resume");

beforeEach(() => {
  hoisted.wrote = [];
  hoisted.refuse = null;
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("the band while every project's triggers are held", () => {
  it("draws nothing unless every project's triggers are held, or before the list is read", () => {
    draw(list(0, undefined));
    expect(container.innerHTML).toBe("");
    draw(null);
    expect(container.innerHTML).toBe("");
  });

  it("says until when, how many were met while held, and what resuming does", () => {
    const until = new Date(Date.now() + 3_600_000);
    draw(list(2, { heldAt: HELD_AT, until: until.toISOString() }));
    const at = formatTimeOfDay(until);
    // The hour may run into tomorrow; then the day is said with the time, which still holds it.
    expect(band()!.querySelector(".trighold__head")!.textContent).toContain(at);
    expect(band()!.querySelector(".trighold__met")!.textContent).toBe(tf("auto.trig.heldMet", { n: 2 }));
    expect(band()!.querySelector(".trighold__lead")!.textContent).toBe(t("auto.trig.heldLead"));
    expect(resume()!.textContent).toBe(t("auto.trig.resumeNow"));
  });

  it("says a hold with no end lasts until resumed, and a nought met", () => {
    draw(list(0, { heldAt: HELD_AT }));
    expect(band()!.querySelector(".trighold__head")!.textContent)
      .toBe(tf("auto.trig.heldHead", { until: t("auto.trig.untilResumed") }));
    expect(band()!.querySelector(".trighold__met")!.textContent).toBe(tf("auto.trig.heldMet", { n: 0 }));
  });

  it("resumes every project's triggers", async () => {
    draw(list(1, { heldAt: HELD_AT }));
    await act(async () => resume()!.click());
    expect(hoisted.wrote).toEqual(["resume null"]);
    expect(container.querySelector("[role=alert]")).toBeNull();
  });

  it("says a refused resume in the band", async () => {
    hoisted.refuse = "the store is locked";
    draw(list(1, { heldAt: HELD_AT }));
    await act(async () => resume()!.click());
    expect(container.querySelector("[role=alert]")!.textContent).toContain("the store is locked");
    expect(resume()!.disabled).toBe(false);
  });
});
