// @vitest-environment jsdom
// The trap is in the asynchrony: the task arrives later, via useTask, so at the moment a reply is
// requested the pane still says "not found" and there is no comment box in the DOM. Aim the focus at
// it right then, without holding the request, and the focus is spent on a null ref and lost — the
// pane opens, but the keystrokes fall through to the feed. So every reply-focus test must go through
// **the path where the task arrives late** (the first paint says "not found"), which means using a
// task id that is not warm in the cache.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it } from "vitest";
import { TaskDetailPane } from "./TaskDetailPane";
import { StoreProvider } from "../store/store";
import { applySnapshot, getSnapshot, loadSnapshot } from "../core/snapshot";
import { RefNavProvider, type RefNav } from "../core/refNav";
import { addTask } from "../core/mutations";
import { statusLabel, t, tn } from "../core/i18n";
import { taskRef } from "../core/idref";
import type { Status, TaskCard } from "../mock/types";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

const commentBox = () => container.querySelector<HTMLTextAreaElement>("textarea.writebox__input");
const tabButton = (label: string) =>
  Array.from(container.querySelectorAll("button")).find((b) => b.textContent === label);

/** Render with these props (re-rendering into the same root is a props update, which is how a reply request arrives late). */
function render(props: {
  taskId: number;
  focusCommentAt?: number;
  editCommentAt?: { commentId: number; nonce: number };
}) {
  act(() =>
    root.render(createElement(StoreProvider, null, createElement(TaskDetailPane, props))),
  );
}

/** Wait for useTask (useQuery) to resolve; until it does, the pane renders "not found". */
async function settle() {
  await act(async () => {
    await new Promise((r) => setTimeout(r, 0));
  });
}

beforeAll(async () => {
  await loadSnapshot();
});

beforeEach(() => {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("TaskDetailPane reply focus", () => {
  it("even when the task arrives later, focus lands the moment the comment box is rendered", async () => {
    render({ taskId: 1, focusCommentAt: 1 });
    expect(commentBox()).toBeNull();
    expect(container.textContent).toContain(t("detail.notFound"));

    await settle();

    const box = commentBox();
    expect(box).not.toBeNull();
    expect(document.activeElement).toBe(box);
  });

  it("even while on the activity tab, it returns to the detail tab and focuses the comment box", async () => {
    render({ taskId: 3 });
    await settle();

    act(() => tabButton(t("detail.tab.activity"))!.click());
    expect(commentBox()).toBeNull(); // The comment box lives on the detail tab and nowhere else

    render({ taskId: 3, focusCommentAt: 1 });
    await settle();

    const box = commentBox();
    expect(box).not.toBeNull();
    expect(document.activeElement).toBe(box);
  });
});

describe("TaskDetailPane finishing a creation", () => {
  // The pane the compose form hands over to is where a creation is ended (`AMB-D-554`): the task it just
  // made is still being created, so the row saying so has to be there, and pressing it has to clear the
  // premise rather than merely hide the row.
  it("a task just created says it is still being created, and the button ends that", async () => {
    const id = await addTask(null, "作りかけ");
    expect(id).not.toBeNull();
    render({ taskId: id! });
    await settle();

    expect(container.textContent).toContain(t("chip.draft"));
    const finish = Array.from(container.querySelectorAll("button"))
      .find((b) => b.textContent === t("detail.finishCreating"));
    expect(finish).toBeDefined();

    await act(async () => { finish!.click(); });
    await settle();

    expect(container.textContent).not.toContain(t("chip.draft"));
    expect(Array.from(container.querySelectorAll("button")).some((b) => b.textContent === t("detail.finishCreating")))
      .toBe(false);
  });
});

describe("TaskDetailPane dating the task", () => {
  // Named by what the row says rather than by where it stands: the class the stamps wear is worn by
  // every quiet line on the pane, so the first one carrying it is whichever the layout puts first.
  const stampsRow = () =>
    [...container.querySelectorAll(".meta")].find((e) => e.textContent?.includes(t("detail.created"))) ?? null;

  // The question the page could not answer before: how long has this been sitting here. The stamp is
  // written in the reader's locale, so the assertion is on the year rather than on a formatted string.
  it("says when the task was written, and when it was last written to", async () => {
    render({ taskId: 1 }); // The fixture that has moved since it was filed (mock/data.ts)
    await settle();

    const meta = stampsRow();
    expect(meta).not.toBeNull();
    expect(meta!.textContent).toContain(t("detail.updated"));
    // Both stamps are there — filed in June, last written to a fortnight later.
    expect(meta!.textContent).toMatch(/2026/);
    expect(meta!.querySelector(`[title="${t("detail.updatedHint")}"]`)).not.toBeNull();
  });

  it("says nothing about an update on a task nobody has written to since", async () => {
    render({ taskId: 2 }); // Filed and untouched: created and updated are the same instant
    await settle();

    const meta = stampsRow();
    expect(meta).not.toBeNull();
    expect(meta!.textContent).toContain(t("detail.created"));
    expect(meta!.textContent).not.toContain(t("detail.updated"));
  });
});

describe("TaskDetailPane targeted edit", () => {
  it("the comment named by the pencil becomes an edit box carrying its body text", async () => {
    render({ taskId: 1, editCommentAt: { commentId: 2, nonce: 1 } });
    await settle();

    const drafts = Array.from(container.querySelectorAll<HTMLTextAreaElement>("textarea.writebox__input"))
      .filter((el) => el.value !== "");
    expect(drafts).toHaveLength(1); // The new-comment box is empty; only the edit box carries text
    expect(drafts[0].value).toContain("先方確認待ち");
  });

  it("with nothing named, no row becomes an edit box", async () => {
    render({ taskId: 1 });
    await settle();

    const drafts = Array.from(container.querySelectorAll<HTMLTextAreaElement>("textarea.writebox__input"))
      .filter((el) => el.value !== "");
    expect(drafts).toHaveLength(0);
  });
});

describe("TaskDetailPane waiting on values", () => {
  // The fifth premise (`AMB-D-990`) sits with the other things a task waits on — without it the pane
  // reads as though the task could start — and each value is a way to the axis it is closed in.
  it("names each value it waits on, and a press opens the task's project on that value's axis", async () => {
    const id = await addTask(null, "後ろの段");
    const task = getSnapshot().tasks.find((x) => x.id === id)!;
    Object.assign(task, {
      ready: false,
      projectId: 1,
      waitingOnValues: [{ dimensionId: 7, axis: "リリース", value: "v1" }],
    });
    const opened: string[] = [];
    const nav: RefNav = { openDimension: (project, dimension) => opened.push(`${project}:${dimension}`) };
    act(() => root.render(
      createElement(RefNavProvider, {
        value: nav,
        children: createElement(StoreProvider, null, createElement(TaskDetailPane, { taskId: id! })),
      }),
    ));
    await settle();

    expect(container.textContent).toContain(t("detail.waitingOnValues"));
    const value = Array.from(container.querySelectorAll("button"))
      .find((b) => b.getAttribute("title") === t("detail.waitingOnValuesHint"));
    expect(value?.textContent).toContain("v1 (リリース)");
    act(() => value!.click());
    expect(opened).toEqual(["1:7"]);
  });
});

describe("TaskDetailPane dependencies", () => {
  // Numbered here rather than by `addTask`, whose browser mock takes the id from the clock: tasks made in
  // the same millisecond would share one. The count runs on across tests, so no id is warm in the cache.
  let lastId = 9000;

  /** A task with these blockers and dependents, each named by its status and place, and the pane open on it. */
  async function open(blockers: Status[], dependents: Status[], own: Status = "todo") {
    const snap = getSnapshot();
    const card = (title: string, status: Status, blockedBy: TaskCard["blockedBy"] = []): TaskCard => {
      const id = ++lastId;
      return { ...snap.tasks[0], id, ref: taskRef(id), title, status, blockedBy };
    };
    const ahead = blockers.map((s, i) => card(`先行${i}-${s}`, s));
    const task = card("本体", own, ahead.map((b) => ({ id: b.id, name: b.title, status: b.status })));
    const behind = dependents.map((s, i) => card(`後続${i}-${s}`, s, [{ id: task.id, name: task.title, status: task.status }]));
    applySnapshot({ ...snap, tasks: [...snap.tasks, ...ahead, task, ...behind] });
    const selected: number[] = [];
    act(() => root.render(
      createElement(RefNavProvider, {
        value: { selectTask: (n: number) => { selected.push(n); } } as RefNav,
        children: createElement(StoreProvider, null, createElement(TaskDetailPane, { taskId: task.id })),
      }),
    ));
    await settle();
    await settle();
    return { before: ahead.map((b) => b.id), after: behind.map((d) => d.id), selected };
  }

  const boxes = () => [...container.querySelectorAll<HTMLElement>(".deps")];
  const rows = (box: HTMLElement) => [...box.querySelectorAll<HTMLButtonElement>(".deps__row")];
  const icons = (box: HTMLElement) => rows(box).map((r) => r.querySelector("svg")!.getAttribute("data-icon"));
  const red = (box: HTMLElement) => rows(box).map((r) => r.querySelectorAll(".step-stop").length > 0);
  const note = (box: HTMLElement) => box.querySelector(".deps__note")?.textContent ?? null;

  it("lists both ends, ended tasks included, and reddens only the blocker still in the way", async () => {
    const { before } = await open(["in_progress", "done", "rejected"], ["todo", "done"]);
    const [blockers, dependents] = boxes();

    expect(blockers.querySelector("h3")!.textContent).toBe(`${t("detail.blockers")} 3`);
    expect(note(blockers)).toBe(tn("detail.blockersOpen", 1));
    expect(icons(blockers)).toEqual(["blocked", "check", "close"]);
    expect(red(blockers)).toEqual([true, false, false]);
    expect(rows(blockers)[0].textContent)
      .toBe(`先行0-in_progress${taskRef(before[0])}${statusLabel("in_progress")}`);

    expect(dependents.querySelector("h3")!.textContent).toBe(`${t("detail.dependents")} 2`);
    expect(note(dependents)).toBe(t("detail.dependentsWaiting"));
    expect(icons(dependents)).toEqual(["circle", "check"]);
    expect(red(dependents)).toEqual([false, false]);
  });

  it("keeps the box once every blocker has ended, and says so", async () => {
    await open(["done", "rejected"], []);
    expect(boxes()).toHaveLength(1);
    expect(note(boxes()[0])).toBe(t("detail.depsAllEnded"));
    expect(red(boxes()[0])).toEqual([false, false]);
  });

  it("holds nothing back on a task that has itself ended", async () => {
    await open(["todo"], ["todo"], "done");
    expect(boxes().map(note)).toEqual([null, null]);
    expect(red(boxes()[0])).toEqual([false]);
  });

  it("opens the task a row names", async () => {
    const { before, after, selected } = await open(["todo"], ["todo"]);
    for (const box of boxes()) act(() => rows(box)[0].click());
    expect(selected).toEqual([before[0], after[0]]);
  });

  it("draws no box for a task with neither", async () => {
    await open([], []);
    expect(container.textContent).toContain("本体");
    expect(boxes()).toHaveLength(0);
  });
});
