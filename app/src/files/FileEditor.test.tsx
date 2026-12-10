// @vitest-environment jsdom
// What is drawn while the editor is on its way, and what is left when it never arrives.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const loading = vi.hoisted(() => ({ fail: null as ((why: unknown) => void) | null }));

// The editor lays itself out by measuring, which jsdom cannot do — and what is under test is the
// wait before it arrives, so it never does unless a test turns it away.
vi.mock("./editorLoad", () => ({
  mountEditor: () => new Promise((_, reject) => { loading.fail = reject; }),
}));

import { FileEditor } from "./FileEditor";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  loading.fail = null;
});

const waiting = () => host.querySelector("pre.files__text")?.textContent ?? null;

describe("the editor's wait", () => {
  it("draws a short file whole while the editor loads", () => {
    act(() => root.render(<FileEditor text={"select 1;\n"} editable name="a.sql" />));
    expect(waiting()).toBe("select 1;\n");
  });

  /** A file cut at the read cap is five megabytes, and drawing all of it in the wrapping `<pre>`
   *  held the window for seconds before the editor could replace it. */
  it("draws only the head of a long file while the editor loads", () => {
    const text = "x".repeat(1_000_000);
    act(() => root.render(<FileEditor text={text} editable={false} name="a.sql" />));
    expect(waiting()).toBe("x".repeat(20_000));
  });

  it("draws the whole text once the editor is not coming", async () => {
    const text = "x".repeat(1_000_000);
    act(() => root.render(<FileEditor text={text} editable={false} name="a.sql" />));
    await act(async () => { loading.fail?.(new Error("no editor")); });
    expect(waiting()).toBe(text);
  });
});
