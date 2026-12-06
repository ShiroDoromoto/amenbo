// @vitest-environment jsdom
// What the row above a pane is headed with, and where that comes from.
//
// **The pane's own name, and the folder until it has one.** A frame that has never been named is not
// a frame with nothing to call it: it is working somewhere, and where is a fact rather than a message
// from whatever is running in it (`AMB-D-748`). What is pinned here is that the folder gives way the
// moment a name arrives and never the other way round, and that a pane that has never had a terminal
// has no row at all — the face there is the invitation to choose a folder.
import { beforeEach, afterEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("./frames", async (orig) => ({
  ...(await orig<typeof import("./frames")>()),
  frameNames: async () => new Map<string, string>(),
}));

const { mountPlate, plateName } = await import("./plate");

let host: HTMLElement;
let plate: ReturnType<typeof mountPlate>;

/** The place this pane is in — drawn once by the window that opened it (`./layout`). */
const FRAME = "7b3f0c1e-2d4a-4c88-9a51-6e0d2f83b114";

/** The row is put up again once the ledger has answered what the pane is holding, which is a
 *  question out over the boundary — so what it says is read after that has come back. */
const settled = () => new Promise((done) => setTimeout(done, 0));

/** What the row is headed with now, or null where there is no row. */
const heading = () => host.querySelector<HTMLElement>(".plate:not([hidden]) .plate__name")?.textContent ?? null;

beforeEach(() => {
  host = document.createElement("div");
  plate = mountPlate(host, FRAME, 199);
});

afterEach(() => plate.stop());

describe("what the row above a pane is headed with", () => {
  it("says nothing about a frame no terminal has ever run in", () => {
    expect(heading()).toBeNull();
  });

  it("is the folder the terminal was started in", async () => {
    plate.opened("/work/amenbo");
    await settled();
    expect(heading()).toBe("amenbo");
  });

  it("gives way to a name the moment there is one, and does not come back over it", async () => {
    plate.opened("/work/amenbo");
    await settled();
    plate.named(new Map([[FRAME, "the migration"]]));
    expect(heading()).toBe("the migration");
    // A naming that was refused answers with the name that stood (`./frames`), so the row never has
    // to work out which of two names is the frame's.
    plate.named(new Map([[FRAME, "the migration"]]));
    expect(heading()).toBe("the migration");
  });

  it("is empty for a pane whose terminal was started nowhere in particular", async () => {
    plate.opened(null);
    await settled();
    expect(heading()).toBe("");
  });
});

describe("the row above a run's pane", () => {
  /** A run's step, as the face hands it to the pane it opens the step in (`../shell/WorkspaceFace`). */
  const run = {
    automation: "nightly triage",
    run: 14,
    step: "triage",
    automationId: 3,
    placement: null,
    box: null,
    builtin: false,
    interactive: false,
    by: null,
    stepBy: null,
    cleanRoom: false,
    command: null,
    startedAt: null,
    action: null,
    task: null,
    state: null,
  };

  // A step whose terminal the host could not start never says it opened (`AMB-T-5636`), and the row
  // is still what says which run that pane is.
  it("is headed with the automation before, or without, a terminal opening in it", async () => {
    plate.stop();
    plate = mountPlate(host, FRAME, 199, run);
    await settled();
    expect(heading()).toBe("nightly triage");
  });

  // A card for a pane that is not drawn is named by the same answer (`../shell/PaneOrder`).
  it("is the automation over the place's name, and the place's name where the automation is gone", () => {
    const names = new Map([[FRAME, "place"]]);
    expect(plateName(run, names, FRAME, "/work/repo")).toBe("nightly triage");
    expect(plateName({ ...run, automation: "" }, names, FRAME, "/work/repo")).toBe("place");
    expect(plateName(null, new Map(), FRAME, "/work/repo")).toBe("repo");
  });
});
