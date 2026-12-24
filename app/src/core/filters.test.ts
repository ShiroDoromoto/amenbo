import { describe, it, expect } from "vitest";
import { chosenDecisionStates, decisionFilterDimensions, filterDimensions, parseRefQuery, selectionFilter, selectionKey } from "./filters";

describe("filters: user-defined classifications (unified dimension)", () => {
  const dim = {
    id: 1, name: "カテゴリー", notes: "", cardinality: "single" as const, role: "none" as const, ordered: false,
    showOnCard: false, required: false,
    sequential: false, appliesTo: "both" as const,
    values: [{ id: 11, name: "バグ", closed: false }, { id: 12, name: "機能", closed: false }],
  };

  it("appends a user-defined classification that has values as a trailing filter dimension", () => {
    const dims = filterDimensions([dim]);
    const custom = dims[dims.length - 1];
    expect(custom.id).toBe("dim:1");
    expect(custom.label()).toBe("カテゴリー");
    expect(custom.options.map((o) => o.value)).toEqual(["11", "12"]);
    expect(custom.options.map((o) => o.label())).toEqual(["バグ", "機能"]);
  });

  // Closing a value retires it from what a record is newly filed under and from nothing else
  // (`AMB-D-829`). Asking what carried a finished release is the whole reason to close one rather than
  // delete it, so the filter is the face that draws no distinction — unlike the picker and the board.
  it("offers a closed value as a filter option like any other, and still narrows by it", () => {
    const retired = { ...dim, values: [dim.values[0], { ...dim.values[1], closed: true }] };
    const withClosed = filterDimensions([retired]);
    const axis = withClosed.find((d) => d.id === "dim:1")!;

    expect(axis.options.map((o) => o.label())).toEqual(["バグ", "機能"]);
    expect(selectionFilter(withClosed, { "dim:1": ["12"] })).toBe("dim:1=12");
  });

  it("does not surface a classification axis with no values as a filter dimension (nothing to narrow)", () => {
    const only = filterDimensions([{ ...dim, id: 2, values: [] }]);
    expect(only.find((d) => d.id === "dim:2")).toBeUndefined();
  });

  it("holds every value of the status axis and no word standing for a group of them (AMB-D-655)", () => {
    const status = filterDimensions().find((d) => d.id === "status")!;
    expect(status.options.map((o) => o.value)).toEqual(["todo", "in_progress", "blocked", "done", "rejected"]);
  });
});

describe("selectionFilter: the selection as core's filter expression", () => {
  const dim = {
    id: 1, name: "カテゴリー", notes: "", cardinality: "single" as const, role: "none" as const, ordered: false,
    showOnCard: false, required: false,
    sequential: false, appliesTo: "both" as const,
    values: [{ id: 11, name: "バグ", closed: false }, { id: 12, name: "機能", closed: false }],
  };
  const dims = filterDimensions([dim]);

  it("writes each narrowing axis once, its values joined by a comma", () => {
    expect(selectionFilter(dims, { assignee: ["me", "none"], priority: ["high"] }))
      .toBe("assignee:none,me priority:high");
  });

  it("writes a classification axis once per value, and leaves out the axes it is told to skip", () => {
    expect(selectionFilter(dims, { status: ["done"], "dim:1": ["11", "12"] }, ["status"]))
      .toBe("dim:1=11 dim:1=12");
  });

  it("drops values that name no option, and is empty when nothing narrows", () => {
    // A value left behind by a deleted dimension value must not empty the board.
    expect(selectionFilter(dims, { "dim:1": ["99"], status: ["retired"], priority: [] })).toBe("");
    expect(selectionFilter(dims, { "dim:1": ["99", "11"] })).toBe("dim:1=11");
    expect(selectionFilter(dims, {})).toBe("");
  });
});

describe("selectionKey: the same set is the same key", () => {
  it("reads the same whichever order the values were pressed in", () => {
    expect(selectionKey({ status: ["rejected", "done"] })).toBe(selectionKey({ status: ["done", "rejected"] }));
  });

  it("drops the axes narrowing nothing, and sorts the ones that do", () => {
    expect(selectionKey({ priority: ["high"], status: [], "dim:1": ["11", "10"] })).toBe("dim:1=10,11&priority=high");
    expect(selectionKey({})).toBe("");
  });
});

describe("parseRefQuery: recognizing ref numbers in the search box", () => {
  it("`#123` / `T-123` are task numbers", () => {
    expect(parseRefQuery("#123")).toEqual({ num: 123, space: "task" });
    expect(parseRefQuery("T-45")).toEqual({ num: 45, space: "task" });
    expect(parseRefQuery("t-45")).toEqual({ num: 45, space: "task" });
  });

  it("`D-80` is a decision number (case-insensitive)", () => {
    expect(parseRefQuery("D-80")).toEqual({ num: 80, space: "decision" });
    expect(parseRefQuery("d-80")).toEqual({ num: 80, space: "decision" });
  });

  it("ignores surrounding whitespace", () => {
    expect(parseRefQuery("  #7  ")).toEqual({ num: 7, space: "task" });
  });

  it("non-ref words, bare numbers, and partial matches are null (fall back to text search)", () => {
    expect(parseRefQuery("")).toBeNull();
    expect(parseRefQuery("バグ修正")).toBeNull();
    expect(parseRefQuery("123")).toBeNull();
    expect(parseRefQuery("#12a")).toBeNull();
    expect(parseRefQuery("fix #12")).toBeNull();
    expect(parseRefQuery("D-")).toBeNull();
  });

  it("a number alone is read as the side the box searches", () => {
    expect(parseRefQuery("123", "task")).toEqual({ num: 123, space: "task" });
    expect(parseRefQuery("123", "decision")).toEqual({ num: 123, space: "decision" });
    // `#<n>` carries no type code either, so the side settles it the same way — the board's own
    // reading, and the decisions list's the other way.
    expect(parseRefQuery("#7", "decision")).toEqual({ num: 7, space: "decision" });
    expect(parseRefQuery("  42  ", "task")).toEqual({ num: 42, space: "task" });
  });

  it("a type code outranks the side the box searches", () => {
    // Typing a decision ref into the board is not a decision drawn on it: the board keeps only what it
    // holds, and the ref says outright this is not one of them.
    expect(parseRefQuery("D-80", "task")).toEqual({ num: 80, space: "decision" });
    expect(parseRefQuery("AMB-T-9", "decision")).toEqual({ num: 9, space: "task" });
  });
});

describe("filters: the decisions tab narrows the same way the board does", () => {
  const dim = {
    id: 1, name: "テーマ", notes: "", cardinality: "single" as const, role: "none" as const, ordered: false,
    showOnCard: false, required: false,
    sequential: false, appliesTo: "both" as const,
    values: [{ id: 11, name: "メイン", closed: false }, { id: 12, name: "会話の窓", closed: false }],
  };
  const dims = decisionFilterDimensions([dim]);
  // What the tab sends to core: the project's axes as a filter expression, the status axis as states.
  const sent = (sel: Record<string, string[]>) => [selectionFilter(dims, sel, ["status"]), chosenDecisionStates(sel)];

  it("offers the status axis, then the project's own axes", () => {
    expect(dims.map((d) => d.id)).toEqual(["status", "dim:1"]);
    expect(dims[0].options.map((o) => o.value)).toEqual(["draft", "decided", "rejected", "superseded"]);
  });

  it("writes classification into the filter, one token per value, and an axis with nothing chosen not at all", () => {
    expect(sent({ "dim:1": ["11"] })).toEqual(["dim:1=11", []]);
    expect(sent({ "dim:1": ["11", "12"] })).toEqual(["dim:1=11 dim:1=12", []]);
    expect(sent({})).toEqual(["", []]);
    expect(sent({ status: [], "dim:1": [] })).toEqual(["", []]);
  });

  it("sends every chosen state beside the filter, never inside it", () => {
    expect(sent({ status: ["superseded", "draft"], "dim:1": ["12"] })).toEqual(["dim:1=12", ["draft", "superseded"]]);
  });

  it("drops a value that names no option, so a stale selection narrows nothing", () => {
    expect(sent({ status: ["retired"], "dim:1": ["99"] })).toEqual(["", []]);
  });

  it("does not surface an axis with no values (nothing to narrow)", () => {
    expect(decisionFilterDimensions([{ ...dim, id: 2, values: [] }]).map((d) => d.id)).toEqual(["status"]);
  });
});
