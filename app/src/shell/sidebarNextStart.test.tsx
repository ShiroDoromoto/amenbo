// @vitest-environment jsdom
// The "Automations" row says when a trigger next starts on its own (`AMB-D-1275`): what core counts as
// the next start, the one `automation trigger-list` prints (`AMB-D-1277`), and nothing where none will.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const hoisted = vi.hoisted(() => ({ next: null as string | null }));

vi.mock("../store/store", () => ({ useStore: () => ({ moveProject: () => {} }) }));
vi.mock("../mock/adapter", () => ({
  dataAdapter: {
    smartViews: () => [{ id: "inbox" }, { id: "activity" }, { id: "due" }, { id: "automations" }],
    listProjects: () => [],
  },
}));
vi.mock("../core/mailbox", () => ({ useInboxCount: () => 0 }));
vi.mock("../core/reads", () => ({
  useArchivedProjects: () => [],
  useDueCounts: () => ({ stop: 0, heed: 0 }),
}));
vi.mock("../core/automations", () => ({ useNextTriggerStart: () => hoisted.next }));

import { t, tf } from "../core/i18n";
import { nextAtLabel, nextAtShort } from "../core/i18n/format";
import { Sidebar } from "./Sidebar";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

function draw(compact: boolean) {
  act(() => {
    root.render(createElement(Sidebar, {
      nav: { type: "view", id: "inbox" },
      onNav: () => {},
      compact,
      onCompact: () => {},
    }));
  });
}

const row = () => container.querySelector<HTMLElement>(`[aria-label^="${t("smartview.automations")}"]`)!;

beforeEach(() => {
  hoisted.next = null;
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("the automations row's next start", () => {
  it("says when the next trigger starts, beside the row's name", () => {
    hoisted.next = new Date(2026, 11, 9, 13, 32).toISOString();
    draw(false);
    const words = tf("smartview.automationsNext", { at: nextAtShort(hoisted.next) });
    expect(row().querySelector(".navitem__next")!.textContent).toBe(words);
    // Words, not a count: no round badge.
    expect(row().querySelector(".navitem__count")).toBeNull();
  });

  // Beside the name there is room for the time or the day, not both: the day goes there, and the
  // day with the time goes onto the row's words. The name is the one that keeps its width.
  it("says the day alone beside the name when the next start is on another day", () => {
    const now = new Date();
    hoisted.next = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1, 9, 10).toISOString();
    draw(false);
    const short = tf("smartview.automationsNext", { at: nextAtShort(hoisted.next) });
    const full = tf("smartview.automationsNext", { at: nextAtLabel(hoisted.next) });
    expect(short).not.toBe(full);
    expect(row().querySelector(".navitem__next")!.textContent).toBe(short);
    expect(row().getAttribute("title")).toBe(`${t("smartview.automations")} — ${full}`);
    expect(row().querySelector(".navitem__name")!.classList.contains("navitem__name--first")).toBe(true);
  });

  it("says nothing where no trigger starts on time", () => {
    draw(false);
    expect(row().querySelector(".navitem__next")).toBeNull();
    expect(row().getAttribute("title")).toBe(t("smartview.automations"));
  });

  // Folded, there is no room beside the mark, and its corner holds one count at most (`AMB-D-848`):
  // the time moves onto the row's words instead.
  it("moves onto the row's words when the rail is folded", () => {
    hoisted.next = new Date(2026, 11, 9, 13, 32).toISOString();
    draw(true);
    const words = tf("smartview.automationsNext", { at: nextAtLabel(hoisted.next) });
    expect(row().querySelector(".navitem__next")).toBeNull();
    expect(row().getAttribute("title")).toBe(`${t("smartview.automations")} — ${words}`);
    expect(row().getAttribute("aria-label")).toBe(`${t("smartview.automations")} — ${words}`);
  });
});
