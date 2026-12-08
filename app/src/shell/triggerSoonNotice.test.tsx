// @vitest-environment jsdom
// The notice a minute before a trigger starts (`AMB-D-1275`, `AMB-D-1276`): what it says, the two ways
// to stop the start, and the cross that closes it and stops nothing.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AutomationTriggerRowDto } from "../bindings/bindings";

const hoisted = vi.hoisted(() => ({
  soon: [] as AutomationTriggerRowDto[],
  skip: vi.fn(async (_id: number) => {}),
  enable: vi.fn(async (_id: number, _on: boolean) => {}),
  notice: vi.fn((_msg: string) => {}),
}));

vi.mock("../core/automations", () => ({
  useTriggersStartingSoon: () => hoisted.soon,
  skipAutomationTriggerNext: hoisted.skip,
  setAutomationTriggerEnabled: hoisted.enable,
}));
vi.mock("../core/notice", () => ({ pushNotice: hoisted.notice }));

import { t, tf } from "../core/i18n";
import { TriggerSoonNotice } from "./TriggerSoonNotice";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

function row(id: number, name: string, nextAt = "2026-12-09T01:00:00Z"): AutomationTriggerRowDto {
  return {
    projectId: 1, projectName: "さくら", automationId: 1, automationName: "記事",
    trigger: { id, enabled: true, name, nextAt } as AutomationTriggerRowDto["trigger"],
    startsOnTime: true, pending: 0, atRunLimit: false, metWhileHeld: false,
  };
}

const draw = () => act(() => root.render(createElement(TriggerSoonNotice)));
const cards = () => [...container.querySelectorAll<HTMLElement>('[role="status"]')];
const button = (card: HTMLElement, label: string) =>
  [...card.querySelectorAll("button")].find((b) => b.textContent === label || b.getAttribute("aria-label") === label)!;
const press = async (b: HTMLElement) => {
  await act(async () => { b.click(); });
};

beforeEach(() => {
  hoisted.soon = [];
  hoisted.skip.mockReset().mockResolvedValue(undefined);
  hoisted.enable.mockReset().mockResolvedValue(undefined);
  hoisted.notice.mockReset();
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("the notice a minute before a trigger starts", () => {
  it("is not there where nothing starts within the minute", () => {
    draw();
    expect(cards()).toHaveLength(0);
  });

  it("says it starts in a minute, which trigger, and whose", () => {
    hoisted.soon = [row(7, "記事の作業の起票")];
    draw();
    const [card] = cards();
    expect(card!.textContent).toContain(t("triggerSoon.title"));
    expect(card!.textContent).toContain(
      tf("triggerSoon.what", { trigger: "記事の作業の起票", project: "さくら", automation: "記事" }),
    );
    expect(button(card!, t("triggerSoon.skip"))).toBeTruthy();
    expect(button(card!, t("triggerSoon.off"))).toBeTruthy();
  });

  it("names its project and automation alone where the trigger has no name", () => {
    hoisted.soon = [row(7, "  ")];
    draw();
    expect(cards()[0]!.querySelector(".triggersoon__what")!.textContent).toBe(
      tf("triggerSoon.whatUnnamed", { project: "さくら", automation: "記事" }),
    );
  });

  it("skips the start about to be made, and closes", async () => {
    hoisted.soon = [row(7, "起票")];
    draw();
    await press(button(cards()[0]!, t("triggerSoon.skip")));
    expect(hoisted.skip).toHaveBeenCalledWith(7);
    expect(hoisted.enable).not.toHaveBeenCalled();
    expect(cards()).toHaveLength(0);
  });

  it("switches the trigger off, and closes", async () => {
    hoisted.soon = [row(7, "起票")];
    draw();
    await press(button(cards()[0]!, t("triggerSoon.off")));
    expect(hoisted.enable).toHaveBeenCalledWith(7, false);
    expect(hoisted.skip).not.toHaveBeenCalled();
    expect(cards()).toHaveLength(0);
  });

  it("says what core refused on the toast", async () => {
    hoisted.skip.mockRejectedValue("trigger '7' is switched off, so it has no next time to skip");
    hoisted.soon = [row(7, "起票")];
    draw();
    await press(button(cards()[0]!, t("triggerSoon.skip")));
    expect(hoisted.notice).toHaveBeenCalledWith("trigger '7' is switched off, so it has no next time to skip");
  });

  it("closes on the cross without writing, and stays closed for that start but not the next", async () => {
    hoisted.soon = [row(7, "起票")];
    draw();
    await press(button(cards()[0]!, t("triggerSoon.close")));
    expect(cards()).toHaveLength(0);
    expect(hoisted.skip).not.toHaveBeenCalled();
    expect(hoisted.enable).not.toHaveBeenCalled();
    draw();
    expect(cards(), "the same start is not announced again").toHaveLength(0);
    hoisted.soon = [row(7, "起票", "2026-12-09T01:30:00Z")];
    draw();
    expect(cards(), "the next start is").toHaveLength(1);
  });

  it("stacks the starts falling in the same minute, soonest at the bottom", () => {
    hoisted.soon = [row(1, "先", "2026-12-09T01:00:10Z"), row(2, "後", "2026-12-09T01:00:40Z")];
    draw();
    expect(cards().map((c) => c.querySelector(".triggersoon__what")!.textContent!.slice(0, 1))).toEqual(["後", "先"]);
  });
});
