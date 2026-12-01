// @vitest-environment jsdom
// Which half of the file face is up.
//
// The panel opens on the memo, and the reason is not which of the two is used more: the memo is
// opened by a person who wants it, and nothing is lost by its being closed (`../talk/columns`).
// After the first run the default has nothing to say — what is up is whichever half the person left
// up, which is the project's own answer and is kept between runs — or, for a project that has kept
// none yet, the one this device kept before the answer was per project. With no file open, the files
// half is drawn as the memo.
//
// **The top row does not choose a half.** It opens the column and closes it, and the half is the
// column's own row of tabs (`../files/FilesPanel`), so what is pinned here is the answer being kept
// rather than the press that sets it.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PaneEvents, PaneStart } from "../talk/terminal";

vi.mock("../mock/adapter", () => ({
  dataAdapter: { listProjects: () => [{ id: 1, name: "amenbo" }] },
}));
vi.mock("../core/boundFolders", () => ({
  useBoundFolders: () => ({
    all: [{ path: "/repo", exists: true }],
    live: [{ path: "/repo", exists: true }],
    answered: true,
  }),
}));

// The frame a slot puts up, stood in for: what is under test is the row above the panes and the
// panel beside them, neither of which needs a terminal to be running.
vi.mock("../talk/agent", () => ({
  mountAgentFrame: (
    _host: HTMLElement,
    _lang: string,
    on: PaneEvents,
    start: PaneStart = {},
  ) => {
    on.opened(start.session ?? "s1", "/repo", null);
    return Promise.resolve(() => {});
  },
}));

import { WorkspaceFace } from "./WorkspaceFace";
import { t } from "../core/i18n";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

const q = (sel: string) => container.querySelector<HTMLElement>(sel);
const click = async (el: HTMLElement | null) => {
  await act(async () => { el?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
};
/** A button on the top row, by what it says. */
const bar = (name: string) =>
  [...container.querySelectorAll<HTMLElement>(".workspace__bar button")]
    .find((one) => (one.getAttribute("aria-label") ?? one.textContent) === name) ?? null;
/** What the top row offers for the reading column. */
const sides = () =>
  [...container.querySelectorAll<HTMLElement>(".workspace__sides button")]
    .map((one) => one.textContent);

const mount = async () => {
  await act(async () => {
    root.render(createElement(WorkspaceFace, { onWindow: () => {}, note: null }));
  });
};

beforeEach(() => {
  // What half is up is kept between runs, so a test that inherited the last one's answer would be
  // testing the run before it (`../talk/columns`).
  localStorage.clear();
  // Wide enough for the panes to have columns beside them rather than drawers.
  window.innerWidth = 1600;
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("the half the file face opens on", () => {
  it("is the memo, and the top row asks for the column rather than for a half", async () => {
    await mount();
    expect(q(".memo__field")).not.toBeNull();
    // One control, and what it says is the column it opens. Two of them said the halves once, and
    // the half is the column's own row of tabs to choose.
    expect(sides()).toEqual([t("files.side")]);
  });

  // With no file open the files half has nothing to draw, so the memo is what is up whichever half
  // was kept (`../files/FilesPanel`) — and drawing it leaves the kept answer as it was.
  it("is the memo while nothing is open, without rewriting the half that was up last", async () => {
    localStorage.setItem("amenbo.workspace.sideTab", "files");
    localStorage.setItem("amenbo.workspace.sideTab.1", "files");
    await mount();
    expect(q(".memo__field")).not.toBeNull();
    // Neither the project's answer nor the device's one it stands over.
    expect(localStorage.getItem("amenbo.workspace.sideTab.1")).toBe("files");
    expect(localStorage.getItem("amenbo.workspace.sideTab")).toBe("files");
  });

  // Put away in this project, it stays put away in this project and nowhere else (`AMB-D-1233`).
  it("keeps the column put away for the project it was put away in", async () => {
    await mount();
    await click(bar(t("files.side")));
    expect(localStorage.getItem("amenbo.workspace.sideShown.1")).toBe("0");
    expect(localStorage.getItem("amenbo.workspace.sideShown")).toBeNull();
  });

  it("is put away and brought back by the one control, on the half it was left on", async () => {
    await mount();
    await click(bar(t("files.side")));
    expect(q(".workspace__column--side")).toBeNull();
    await click(bar(t("files.side")));
    expect(q(".memo__field")).not.toBeNull();
  });
});
