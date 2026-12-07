// What may fill one of a step's inputs (`AMB-T-5256`).
//
// What these guard: **an output of another kind is never offered**, a wire carrying one kind into the
// same kind; **a step is not offered its own ways out**, which are read after it has run, save the one
// already wired into it; and **the wire drawn last is the one the control shows**, several being
// allowed to land on one input. **What Amenbo fills on an error way out is offered like any other
// output**, while a card leaves it off, every step carrying the same three (`AMB-D-1234`).
import { describe, expect, it } from "vitest";
import { automationGraph, type PicGraph } from "./automationLayout";
import { boundaryChoices, cardIo, choiceKey, wireChoices, wireInto, wireOutOf } from "./automationWires";
import type {
  AutomationDetailDto,
  AutomationPortDto,
  AutomationPlacementDto,
} from "../bindings/bindings";

function port(name: string, kind: AutomationPortDto["kind"]): AutomationPortDto {
  return { name, kind, required: true };
}

function step(
  id: number,
  name: string,
  outputs: AutomationPortDto[],
  inputs: AutomationPortDto[] = [],
): AutomationPlacementDto {
  return {
    id,
    name,
    actionId: 900 + id, global: false,
    prompt: "",
    interactive: false,
    reportToTask: false,
    showHistory: true,
    showNotes: true,
    showDecisions: true,
    showComments: true,
    exits: [{ id: id * 10, name: "完了", outputs }],
    inputs,
    settings: [],
    steps: [],
  };
}

function detail(steps: AutomationPlacementDto[], wires: AutomationDetailDto["wires"] = []): PicGraph {
  return automationGraph({
    id: 7,
    projectId: 1,
    name: "Morning round",
    notes: "",
    archived: false,
    triggers: [],
    roles: [],
    placements: steps,
    edges: [],
    wires,
    maxHeadcount: 10,
    maxRunLimit: 100,
    prioritized: false,
    failureValues: [],
    heldBy: [],
    unsaved: false,
    unsavedRoles: [],
    unsavedWhole: false,
    saveBlocks: [],
  })!;
}

describe("what can fill an input", () => {
  const steps = [
    step(1, "take", [port("note", "value"), port("draft", "file")]),
    step(2, "work", [port("report", "value")], [port("note", "value")]),
  ];
  const one = detail(steps);

  it("offers only the outputs that carry the same kind", () => {
    const choices = wireChoices(one, 2, port("note", "value"));
    expect(choices.map((c) => c.portName)).toEqual(["note"]);
  });

  it("does not offer a spot its own ways out", () => {
    const choices = wireChoices(one, 2, port("report", "value"));
    expect(choices.every((c) => c.boxId !== 2)).toBe(true);
    expect(choices.map((c) => c.portName)).toEqual(["note"]);
  });

  it("keeps a wire already drawn from a spot's own way out, and only that one", () => {
    const looped = detail(
      [
        step(1, "take", [port("note", "value")]),
        step(2, "work", [port("report", "value"), port("again", "value")], [port("note", "value")]),
      ],
      [{ id: 1, fromId: 2, fromExitName: "完了", fromPortName: "again", toId: 2, toPortName: "note" }],
    );
    const choices = wireChoices(looped, 2, port("note", "value"));
    expect(choices.map((c) => c.key)).toEqual([choiceKey(1, "完了", "note"), choiceKey(2, "完了", "again")]);
  });

  it("names a choice by the spot, the way out and the output together", () => {
    const choices = wireChoices(one, 2, port("note", "value"));
    expect(choices[0]!.key).toBe(choiceKey(1, "完了", "note"));
  });

  it("shows the wire drawn last where several land on one input", () => {
    const wired = detail(steps, [
      { id: 1, fromId: 1, fromPortName: "note", toId: 2, toPortName: "note" },
      { id: 2, fromId: 1, fromPortName: "other", toId: 2, toPortName: "note" },
    ]);
    expect(wireInto(wired, 2, "note")?.id).toBe(2);
    expect(wireInto(wired, 2, "missing")).toBeUndefined();
  });
});

describe("what crosses the action's own boundary", () => {
  const inner: PicGraph = {
    boxes: [
      step(1, "draft", [port("draft", "file")], [port("title", "value")]),
      step(2, "review", [port("notes", "file")]),
    ],
    edges: [
      { id: 21, fromId: 1, exitName: "完了", ends: "exit", exitTo: "done" },
      { id: 22, fromId: 2, exitName: "完了", ends: "go", toId: 1 },
    ],
    wires: [{ id: 41, fromId: 1, fromExitName: "完了", fromPortName: "draft", toId: 0, toPortName: "result" }],
    boundary: { inputs: [port("title", "value"), port("file", "file")], exits: [] },
  };

  it("offers what the action takes in first, as coming from the action itself", () => {
    const choices = wireChoices(inner, 1, port("title", "value"), "this action");
    expect(choices[0]).toMatchObject({ boxId: 0, boxName: "this action", portName: "title" });
    expect(choices.map((one) => one.portName)).not.toContain("file");
  });

  it("fills a way out of the action only from the steps that leave by it", () => {
    const choices = boundaryChoices(inner, "done", port("result", "file"));
    expect(choices.map((one) => `${one.boxName}:${one.portName}`)).toEqual(["draft:draft"]);
    expect(boundaryChoices(inner, "gave up", port("result", "file"))).toEqual([]);
  });

  it("reads the wire filling a way out's output", () => {
    expect(wireOutOf(inner, "done", "result")?.id).toBe(41);
    expect(wireOutOf(inner, "done", "other")).toBeUndefined();
  });
});

describe("what Amenbo fills on an error way out", () => {
  const fills = (fill: NonNullable<AutomationPortDto["fills"]>, name: string): AutomationPortDto => ({
    name,
    kind: "value",
    required: false,
    fills: fill,
  });
  const failing = step(1, "build", [port("log", "file")]);
  failing.exits.push({
    id: 19,
    name: "*",
    outputs: [fills("kind", "種類"), fills("reason", "理由"), fills("time", "時刻")],
  });
  const graph = detail([failing, step(2, "wait", [], [port("until", "value")])]);

  it("offers each of them to an input of the same kind further on", () => {
    const choices = wireChoices(graph, 2, port("until", "value"));
    expect(choices.map((one) => `${one.exitName}:${one.portName}`)).toEqual(["*:種類", "*:理由", "*:時刻"]);
  });

  it("leaves them off the step's card, which names a person's outputs alone", () => {
    expect(cardIo(graph, 1).outputs).toEqual(["log"]);
  });
});
