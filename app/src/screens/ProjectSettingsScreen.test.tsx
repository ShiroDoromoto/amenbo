// @vitest-environment jsdom
// The DTO can be right (`mismatch` / `legacy` / `pointerMissing` / stale) and the marks still never appear if the
// screen's branching drops them — leaving a broken folder to call itself AI-ready and say nothing. What is
// checked here is the fidelity of row → display.
//
// The folder section is wrapped in `inTauri()`, so we pretend to be inside the Tauri shell. Only the boundaries
// are stubbed (reads, writes, the confirm dialog); the screen's own rendering and branching run for real.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  AgentHookRequestsDto,
  AgentHookWiringDto,
  BoundFolderDto,
} from "../bindings/bindings";

const hoisted = vi.hoisted(() => ({
  /** The folders the list reads (what `fetchBoundFolders` answers). */
  folders: [] as BoundFolderDto[],
  /** Canned answers for the confirm dialog, consumed from the front; once exhausted, everything is OK. */
  answers: [] as boolean[],
  /** What this project answered about starting its AI on Amenbo — null for never asked. */
  consent: null as boolean | null,
  /** What core's per-project walk reports is still waiting to be wired, grouped by harness. */
  waiting: [] as AgentHookWiringDto[],
  /** The catalog and this project's folders, which core answers with whatever is already wired. */
  requests: { tools: [], dirs: [] } as AgentHookRequestsDto,
  /** The writes that were called, arguments and all. */
  calls: [] as Array<Array<number | string>>,
  /** What this machine can start and what this project has kept (`wake_choices`). */
  wake: { candidates: [], offered: [] } as unknown,
  /** The commands that went straight to the host, arguments and all. */
  sent: [] as Array<[string, unknown]>,
  /** The icon the project comes back with (`null` for one that has none). */
  icon: null as string | null,
  /** What `updateProject` was handed, in order — the patch itself, not just the name of the write. */
  patches: [] as Array<Record<string, unknown>>,
  /** What `deleteProject` rejects with — undefined for a delete that goes through. */
  deleteFails: undefined as unknown,
}));

// The device's own answers go by the command seam rather than through `mutations`: which agent a
// project opens with is kept in this machine's settings and not in the store (`crate::wake`).
vi.mock("../core/ipc", () => ({
  invoke: vi.fn(async (cmd: string, args?: unknown) => {
    hoisted.sent.push([cmd, args]);
    if (cmd === "wake_choices") return hoisted.wake;
    return undefined;
  }),
}));

vi.mock("../core/snapshot", async (importOriginal) => {
  const orig = await importOriginal<typeof import("../core/snapshot")>();
  return { ...orig, inTauri: () => true };
});
vi.mock("../core/dialog", () => ({
  confirmDialog: () => Promise.resolve(hoisted.answers.shift() ?? true),
}));
vi.mock("../core/mutations", () => {
  const record = (name: string) => (...args: Array<number | string>) => {
    hoisted.calls.push([name, ...args]);
    return Promise.resolve();
  };
  return {
    fetchProjectSettings: (id: number) =>
      Promise.resolve({ id, name: "検証PJ", notes: "", color: "#9aa7b2", icon: hoisted.icon, view: "board", archived: false }),
    // Baking the small version goes through canvas, which jsdom does not draw — the screen's business is
    // what it does with the two versions, so the bake is answered with a fixed one.
    fileToAvatarDataUrl: () => Promise.resolve("data:image/png;base64,BAKED"),
    fetchBoundFolders: () => Promise.resolve(hoisted.folders),
    bindFolder: record("bindFolder"), unbindFolder: record("unbindFolder"),
    revealFolder: record("revealFolder"), openTerminal: record("openTerminal"),
    pickFolder: () => Promise.resolve(null),
    updateProject: (projectId: number, patch: Record<string, unknown>) => {
      hoisted.calls.push(["updateProject", projectId]);
      hoisted.patches.push(patch);
      return Promise.resolve();
    },
    deleteProject: (projectId: number) => {
      hoisted.calls.push(["deleteProject", projectId]);
      return hoisted.deleteFails === undefined ? Promise.resolve() : Promise.reject(hoisted.deleteFails);
    },
    setProjectArchived: record("setProjectArchived"),
    fetchAgentHookConsent: () => Promise.resolve(hoisted.consent),
    fetchAgentHookProjectWiring: () => Promise.resolve(hoisted.waiting),
    fetchAgentHookRequests: () => Promise.resolve(hoisted.requests),
    clearAgentHookConsent: (projectId: number) => {
      hoisted.calls.push(["clearAgentHookConsent", projectId]);
      hoisted.consent = null;
      return Promise.resolve();
    },
    // The folded MCP block in the same section reads this. It has a screen test of its own
    // (`mcpSetup.test.tsx`); here it offers no app, so it draws nothing and nothing below it moves.
    fetchMcpApps: () => Promise.resolve([]),
    saveMcpBundle: () => Promise.resolve(null),
  };
});

import { ProjectSettingsScreen } from "./ProjectSettingsScreen";
import { errText, t, tf } from "../core/i18n";
import { revealLabelKey } from "../core/platform";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

/** One folder with nothing wrong with it: it exists, it has a pointer, and nothing disagrees. */
function folder(over: Partial<BoundFolderDto> = {}): BoundFolderDto {
  return { id: 1, path: "/w/one", exists: true, mismatch: null, legacy: false, pointerMissing: false, foreign: null, ...over };
}

/** Render the screen and wait until the folder list has hydrated (`fetchBoundFolders`). */
async function render(folders: BoundFolderDto[]) {
  hoisted.folders = folders;
  await act(async () => {
    root.render(createElement(ProjectSettingsScreen, { projectId: 1, onBack: () => {}, onGone: () => {}, onOpenMcp: () => {} }));
    await new Promise((r) => setTimeout(r, 0));
  });
}

/** Find a row by path (a row is the `.field` that holds a `.folderrow`). */
function row(path: string): HTMLElement {
  const code = Array.from(container.querySelectorAll("code.path")).find((c) => c.textContent === path);
  return code!.closest(".field") as HTMLElement;
}
const warnings = (r: HTMLElement) => Array.from(r.querySelectorAll("[role=alert]")).map((e) => e.textContent ?? "");
const buttons = (r: HTMLElement) => Array.from(r.querySelectorAll("button")).map((b) => b.textContent ?? "");
const button = (r: HTMLElement, text: string) =>
  Array.from(r.querySelectorAll("button")).find((b) => b.textContent?.includes(text));

beforeEach(() => {
  hoisted.folders = [];
  hoisted.consent = null;
  hoisted.waiting = [];
  hoisted.requests = { tools: [], dirs: [] };
  hoisted.answers.length = 0;
  hoisted.calls.length = 0;
  hoisted.wake = { candidates: [], offered: [] };
  hoisted.sent.length = 0;
  hoisted.icon = null;
  hoisted.patches.length = 0;
  hoisted.deleteFails = undefined;
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("invariants held by the rows of the linked-folder list", () => {
  it("only a fully healthy row claims \"AI-ready\" and shows no warning or relink", async () => {
    await render([folder()]);
    const r = row("/w/one");
    expect(r.textContent).toContain(t("projset.aiReady"));
    expect(warnings(r)).toEqual([]);
    expect(button(r, t("projset.relink"))).toBeUndefined();
    // It exists, so both ways of opening it are offered. The second is named for the file manager
    // this OS opens, so the label is asked for the same way the screen asks.
    expect(button(r, t("newproj.openTerminal"))).toBeDefined();
    expect(button(r, t(revealLabelKey()))).toBeDefined();
  });

  it("a mismatched row states what conflicts with what and does not drop from the list (id is authoritative)", async () => {
    await render([folder({ mismatch: { projectId: 1, recorded: "old-name", actual: "検証PJ" } })]);
    const r = row("/w/one");
    expect(warnings(r)).toEqual([
      `${tf("projset.folderElsewhere", { recorded: "old-name", projectId: 1, actual: "検証PJ" })}`,
    ]);
    expect(button(r, t("projset.relink"))).toBeDefined();
  });

  it("a mismatch whose target has no slug falls back to \"unnamed\" (so the wording is not full of holes)", async () => {
    await render([folder({ mismatch: { projectId: 1, recorded: "old-name", actual: null } })]);
    expect(warnings(row("/w/one"))[0]).toContain(t("projset.folderNoSlug"));
  });

  it("a legacy-format pointer says it is legacy and guides toward relinking", async () => {
    await render([folder({ legacy: true })]);
    const r = row("/w/one");
    expect(warnings(r)).toEqual([`${t("projset.folderLegacyPointer")}`]);
    expect(button(r, t("projset.relink"))).toBeDefined();
  });

  it("a row with no pointer does not claim \"AI-ready\"", async () => {
    await render([folder({ pointerMissing: true })]);
    const r = row("/w/one");
    expect(r.textContent).not.toContain(t("projset.aiReady"));
    expect(r.textContent).toContain(t("projset.folderNoPointer"));
    expect(warnings(r)).toEqual([`${t("projset.folderNoPointerHint")}`]);
    expect(button(r, t("projset.relink"))).toBeDefined();
  });

  it("a row another store's pointer claims does not claim \"AI-ready\" — the CLI is refused there", async () => {
    await render([folder({ foreign: { recorded: "amenbo-dev", running: "amenbo" } })]);
    const r = row("/w/one");
    expect(r.textContent).not.toContain(t("projset.aiReady"));
    expect(r.textContent).toContain(t("projset.folderOtherStore"));
    // Both names are in the sentence: whose the folder is, and who is looking at it.
    expect(warnings(r)).toEqual([
      `${tf("projset.folderOtherStoreHint", { recorded: "amenbo-dev", running: "amenbo" })}`,
    ]);
    // Claiming the folder for this build is one of the two ways out (the other is to run the build it belongs to).
    expect(button(r, t("projset.relink"))).toBeDefined();
  });

  it("a row whose folder is gone says stale and offers neither an open path nor relink (only unbind)", async () => {
    await render([folder({ exists: false })]);
    const r = row("/w/one");
    expect(r.textContent).toContain(t("projset.folderStale"));
    expect(r.textContent).not.toContain(t("projset.aiReady"));
    // A folder that no longer exists cannot be opened, and no pointer can be written into it — unbinding is all that is left.
    expect(buttons(r)).toEqual([t("projset.unbind")]);
  });

  it("relink rewrites a pointer to this project into that folder", async () => {
    await render([folder({ pointerMissing: true })]);
    await act(async () => {
      button(row("/w/one"), t("projset.relink"))!.click();
      await new Promise((r) => setTimeout(r, 0));
    });
    expect(hoisted.calls).toEqual([["bindFolder", 1, "/w/one"]]);
  });

  it("when broken and healthy rows are mixed, each mark appears only on its own row", async () => {
    await render([folder(), folder({ path: "/w/two", legacy: true })]);
    expect(warnings(row("/w/one"))).toEqual([]);
    expect(warnings(row("/w/two"))).toEqual([`${t("projset.folderLegacyPointer")}`]);
  });
});

/** The consent section, found by its heading. */
function harnessSection(): HTMLElement {
  const head = Array.from(container.querySelectorAll(".settings__h")).find(
    (h) => h.textContent === t("projset.harness"),
  );
  return head!.closest(".settings__section") as HTMLElement;
}
const clearButton = () =>
  Array.from(harnessSection().querySelectorAll("button")).find(
    (b) => b.textContent === t("projset.harnessClear"),
  ) as HTMLButtonElement;
/** The folders the section says are still waiting to be wired. Scoped to its own row, since the request
 *  face below it lists folders too — and those are paste targets rather than work left. */
const waitingList = () => {
  const label = [...harnessSection().querySelectorAll(".settings__k")].find(
    (k) => k.textContent === t("projset.harnessWaiting"),
  );
  const at = label?.closest(".settings__row");
  return at ? [...at.querySelectorAll("li")].map((li) => li.textContent) : [];
};
/** The always-open way to the request text (`AMB-D-670`), which hangs on no notice. */
const requestBlock = () => harnessSection().querySelector(".harnessreq") as HTMLElement | null;
const requestPicker = () => requestBlock()!.querySelector("select") as HTMLSelectElement;
const requestText = () => requestBlock()!.querySelector("pre")!.textContent;
const requestDirs = () => [...requestBlock()!.querySelectorAll("li")].map((li) => li.textContent);
/** What core's per-project walk answers for one harness. The prose in it is core's, not the screen's. */
const waitingOn = (tool: string, dirs: string[]): AgentHookWiringDto => ({
  tool: { tool, label: tool, pasteInto: `.${tool}/settings.json`, request: "REQUEST-A" },
  dirs,
});
/** One catalog row as the request face reads it, its text naming the tool so a swap is legible. */
const tool = (id: string): AgentHookRequestsDto["tools"][number] => ({
  tool: id, label: id, pasteInto: `.${id}/settings.json`, request: `${id} の依頼文`,
});

// The way back out of an answer that is otherwise final (`AMB-D-459`). What the section is judged on is
// that its three states stay three: a refusal and a project nobody has asked are both silent everywhere
// else, and this is the one screen that tells them apart.
describe("the answer about starting this project's AI on Amenbo", () => {
  it("shows a yes as a yes, with the way back out of it offered", async () => {
    hoisted.consent = true;
    await render([]);
    expect(harnessSection().textContent).toContain(t("projset.harnessYes"));
    expect(clearButton().disabled).toBe(false);
  });

  it("shows a refusal as a refusal rather than as silence", async () => {
    hoisted.consent = false;
    await render([]);
    expect(harnessSection().textContent).toContain(t("projset.harnessNo"));
    expect(harnessSection().textContent).not.toContain(t("projset.harnessUnanswered"));
    expect(clearButton().disabled).toBe(false);
  });

  // Never asked is not a no: it is the state the question is put from, so there is nothing to clear.
  it("keeps a project that was never asked apart from one that said no, and offers it no clearing", async () => {
    hoisted.consent = null;
    await render([]);
    expect(harnessSection().textContent).toContain(t("projset.harnessUnanswered"));
    expect(clearButton().disabled).toBe(true);
  });

  it("clears a refusal, landing the screen on never-asked without a reload", async () => {
    hoisted.consent = false;
    await render([]);

    await act(async () => {
      clearButton().click();
      await new Promise((r) => setTimeout(r, 0));
    });

    expect(hoisted.calls).toContainEqual(["clearAgentHookConsent", 1]);
    expect(harnessSection().textContent).toContain(t("projset.harnessUnanswered"));
    expect(clearButton().disabled).toBe(true);
  });

  // The board carries one standing notice and no more (`AMB-D-535`), so the report about unwired folders
  // is not always the one on it. This is where it is legible whatever the board is showing — the reason
  // narrowing the board to one notice does not lose the work behind the rest.
  it("lists the folders still waiting to be wired, whether or not the board is showing them", async () => {
    hoisted.waiting = [waitingOn("claude-code", ["/w/one", "/w/two"])];
    await render([]);

    expect(waitingList()).toEqual(["/w/one", "/w/two"]);
  });

  // A folder that names no tool it uses is waiting on every harness in the catalog, so core answers with
  // the same path under each. Listed by tool it would read as one folder left per tool.
  it("lists a folder once however many harnesses are waiting on it", async () => {
    hoisted.waiting = [
      waitingOn("claude-code", ["/w/one", "/w/two"]),
      waitingOn("cursor", ["/w/one", "/w/two"]),
    ];
    await render([]);

    expect(waitingList()).toEqual(["/w/one", "/w/two"]);
  });

  // An empty list is what "every folder here is wired" looks like, and it needs no sentence of its own —
  // a heading standing over nothing reads as a report that failed rather than as nothing to report.
  it("says nothing where no folder is waiting", async () => {
    await render([]);

    expect(harnessSection().textContent).not.toContain(t("projset.harnessWaiting"));
  });
});

// The way to the text that never closes (`AMB-D-670`). Everything above hangs on core's notice and goes
// quiet as the wiring lands — which is exactly the state a reader changing tools arrives in, and the state
// in which the GUI used to offer them nothing at all.
describe("taking the request whatever the report has gone quiet about", () => {
  it("is there with nothing waiting, and offers every tool the catalog holds", async () => {
    hoisted.requests = { tools: [tool("claude-code"), tool("codex-cli")], dirs: ["/w/one"] };
    await render([]);

    expect(waitingList()).toEqual([]);
    expect([...requestPicker().options].map((o) => o.value)).toEqual(["claude-code", "codex-cli"]);
    expect(requestText()).toContain("claude-code の依頼文");
  });

  it("hands over the text for the tool picked, not the one the folders trace", async () => {
    hoisted.waiting = [waitingOn("claude-code", ["/w/one"])];
    hoisted.requests = { tools: [tool("claude-code"), tool("codex-cli")], dirs: ["/w/one"] };
    await render([]);

    await act(async () => {
      const pick = requestPicker();
      pick.value = "codex-cli";
      pick.dispatchEvent(new Event("change", { bubbles: true }));
      await new Promise((r) => setTimeout(r, 0));
    });

    expect(requestText()).toContain("codex-cli の依頼文");
  });

  // Where it is pasted is every folder this project is bound to — not the ones core reports as waiting,
  // which is the list that empties. A project bound to nothing says so rather than heading an empty list.
  it("lists this project's folders as where the text goes, and says so when there are none", async () => {
    hoisted.requests = { tools: [tool("claude-code")], dirs: ["/w/one", "/w/two"] };
    await render([]);
    expect(requestDirs()).toEqual(["/w/one", "/w/two"]);
    expect(harnessSection().textContent).toContain(t("projset.harnessRequestDirs"));

    await act(() => root.unmount());
    root = createRoot(container);
    hoisted.requests = { tools: [tool("claude-code")], dirs: [] };
    await render([]);
    expect(requestDirs()).toEqual([]);
    expect(harnessSection().textContent).not.toContain(t("projset.harnessRequestDirs"));
  });

  // Outside Tauri there is no catalog to read, and a picker with nothing in it is a face that failed
  // rather than one with nothing to say.
  it("draws nothing at all where the catalog came back empty", async () => {
    await render([]);

    expect(requestBlock()).toBeNull();
  });
});

/** What this machine can start, with everything named here installed. */
function startable(ids: string[], kept?: string) {
  return {
    candidates: ids.map((id) => ({ id, label: id, command: id, traced: false, installed: true })),
    offered: ids,
    ...(kept === undefined ? {} : { kept }),
  };
}

/** The picker for which agent this project's panes open with, where the screen drew one. */
function agentPicker(): HTMLSelectElement | undefined {
  return Array.from(container.querySelectorAll<HTMLSelectElement>("select"))
    .find((one) => Array.from(one.options).some((o) => o.textContent === t("projset.agentAuto")));
}

/** Change the picker and save. */
async function pickAgent(value: string) {
  const pick = agentPicker()!;
  await act(async () => {
    pick.value = value;
    pick.dispatchEvent(new Event("change", { bubbles: true }));
  });
  await act(async () => {
    button(container, t("projset.save"))?.click();
    await new Promise((r) => setTimeout(r, 0));
  });
}

// Which agent a project's panes open with is settled the first time one is opened and changed here —
// never by somebody reaching for a different tool on one frame (`../shell/EmptySlot`).
describe("the agent this project's panes open with", () => {
  it("is offered where this machine has more than one to choose between", async () => {
    hoisted.wake = startable(["claude-code", "codex-cli"], "codex-cli");
    await render([folder()]);

    const pick = agentPicker();
    expect(pick, "the project had no way to say what its panes open with").toBeTruthy();
    expect(pick?.value).toBe("codex-cli");
  });

  it("is not drawn where there is nothing to choose between", async () => {
    hoisted.wake = startable(["claude-code"]);
    await render([folder()]);

    expect(agentPicker(), "a choice of one was put to the reader").toBeFalsy();
  });

  it("comes up unset where the project has kept nothing, and settles on what is saved", async () => {
    hoisted.wake = startable(["claude-code", "codex-cli"]);
    await render([folder()]);
    expect(agentPicker()?.value).toBe("");

    await pickAgent("claude-code");

    expect(hoisted.sent).toContainEqual(["wake_remember", { project: 1, agent: "claude-code" }]);
  });

  it("takes the answer back off, so the next pane settles one again", async () => {
    hoisted.wake = startable(["claude-code", "codex-cli"], "codex-cli");
    await render([folder()]);

    await pickAgent("");

    expect(hoisted.sent).toContainEqual(["wake_forget", { project: 1 }]);
    expect(hoisted.sent.map(([name]) => name)).not.toContain("wake_remember");
  });

  it("writes nothing where the reader saved something else", async () => {
    hoisted.wake = startable(["claude-code", "codex-cli"], "codex-cli");
    await render([folder()]);

    await act(async () => {
      button(container, t("projset.save"))?.click();
      await new Promise((r) => setTimeout(r, 0));
    });

    expect(hoisted.sent.map(([name]) => name)).not.toContain("wake_remember");
    expect(hoisted.sent.map(([name]) => name)).not.toContain("wake_forget");
  });

  it("asks about the folders the project is bound to, so a trace in any of them is the project's", async () => {
    hoisted.wake = startable(["claude-code", "codex-cli"]);
    await render([folder({ path: "/w/one" }), folder({ path: "/w/two" }), folder({ path: "/w/gone", exists: false })]);

    expect(hoisted.sent).toContainEqual([
      "wake_choices",
      { project: 1, folders: ["/w/one", "/w/two"] },
    ]);
  });
});

/**
 * The icon is registered as a pair (`AMB-D-839`): the small version the surfaces draw, and the file it
 * was baked from, which core keeps so a larger one can be baked later. What is checked here is that the
 * screen never sends half of it — and that it waits for Save like every other field on the form.
 */
describe("the image a project shows for itself", () => {
  const iconRow = () =>
    Array.from(container.querySelectorAll(".settings__row"))
      .find((r) => r.textContent?.includes(t("projset.iconLabel"))) as HTMLElement;
  const save = () => button(container, t("projset.save"))!;

  /** Hand the hidden file input a file, the way the picker does. jsdom has no DataTransfer. */
  async function choose(bytes: number[]) {
    const input = iconRow().querySelector("input[type=file]") as HTMLInputElement;
    const file = new File([new Uint8Array(bytes)], "logo.png", { type: "image/png" });
    Object.defineProperty(input, "files", { value: [file], configurable: true });
    await act(async () => {
      input.dispatchEvent(new Event("change", { bubbles: true }));
      await new Promise((r) => setTimeout(r, 0));
    });
  }

  it("sends the baked version and the original together, and only once Save is pressed", async () => {
    await render([]);
    await choose([1, 2, 3]);

    // Picking writes nothing on its own — the form is dirty, not saved.
    expect(hoisted.patches).toEqual([]);
    expect(iconRow().querySelector("img")?.getAttribute("src")).toBe("data:image/png;base64,BAKED");

    await act(async () => {
      save().click();
      await new Promise((r) => setTimeout(r, 0));
    });

    expect(hoisted.patches).toHaveLength(1);
    expect(hoisted.patches[0].icon).toBe("data:image/png;base64,BAKED");
    expect(Array.from(hoisted.patches[0].iconOriginal as Uint8Array)).toEqual([1, 2, 3]);
  });

  it("clears with null, and carries no original with it — there is none to keep", async () => {
    hoisted.icon = "data:image/png;base64,OLD";
    await render([]);

    await act(async () => {
      button(iconRow(), t("projset.iconClear"))!.click();
      await new Promise((r) => setTimeout(r, 0));
    });
    await act(async () => {
      save().click();
      await new Promise((r) => setTimeout(r, 0));
    });

    expect(hoisted.patches).toEqual([expect.objectContaining({ icon: null, iconOriginal: undefined })]);
  });

  // A project with no icon has nothing to remove, and the surfaces already say what it falls back to.
  it("offers the removal only where there is an image to remove", async () => {
    await render([]);
    expect(button(iconRow(), t("projset.iconClear"))).toBeUndefined();
    expect(iconRow().textContent).toContain("検");
  });
});

// A failed delete was said above the general section's Save, and in the English the command carries —
// far from the button that was pressed, and in words the reader may not read.
describe("a delete that fails", () => {
  /** The section a heading heads (`.settings__section`). */
  const section = (heading: string) =>
    Array.from(container.querySelectorAll(".settings__h"))
      .find((h) => h.textContent === heading)!
      .closest(".settings__section") as HTMLElement;

  async function pressDelete() {
    await act(async () => {
      button(section(t("projset.danger")), t("projset.delete"))!.click();
      await new Promise((r) => setTimeout(r, 0));
    });
  }

  it("is said beside the delete button, and not above Save", async () => {
    const refusal = { code: "store_busy", message_en: "store is busy" };
    hoisted.deleteFails = refusal;
    await render([]);
    await pressDelete();

    expect(warnings(section(t("projset.danger")))).toEqual([
      tf("projset.deleteFailedWhy", { reason: errText(refusal) }),
    ]);
    expect(warnings(section(t("projset.general")))).toEqual([]);
  });

  it("does not show the English the command carries where the dictionary has no sentence for its code", async () => {
    hoisted.deleteFails = { code: "invalid_value", message_en: "automation 3 is still running" };
    await render([]);
    await pressDelete();

    const said = warnings(section(t("projset.danger")));
    expect(said).toEqual([t("projset.deleteFailed")]);
    expect(said.join("")).not.toContain("automation 3 is still running");
  });

  it("clears what it said once a later delete is pressed", async () => {
    hoisted.deleteFails = { code: "invalid_value", message_en: "x" };
    await render([]);
    await pressDelete();
    hoisted.deleteFails = undefined;
    await pressDelete();

    expect(warnings(section(t("projset.danger")))).toEqual([]);
  });
});
