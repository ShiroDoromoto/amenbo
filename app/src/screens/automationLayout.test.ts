// What the picture of one automation comes out as, checked without a screen (`AMB-T-5255`).
//
// What these guard is the reading, not the pixels: **a task's span is one outline** and the spot
// that takes the next task starts the next one; **depth runs down and the same depth runs across**;
// **what comes after a spot is tied down the left, and what it hands on is not drawn**; **a line
// whose two boxes are not neighbours leaves for a lane**, dashed where it goes back up; **the error
// way out is drawn on every box, as the stop it is where nobody said what follows it**; and **a spot nothing reaches is still
// drawn**, which is the state every half-built automation is in.
import { describe, expect, it } from "vitest";
import { t, tf } from "../core/i18n";
import {
  automationGraph,
  edgeWord,
  layOut,
  marksW,
  openWord,
  pictureOrder,
  picStepBy,
  stepKind,
  stepKindWord,
  wordLeft,
  TAKES_INSET,
  wordW,
  type PicGraph,
  type PicLine,
} from "./automationLayout";
import type {
  AutomationCarrierDto,
  AutomationDetailDto,
  AutomationEdgeDto,
  AutomationPortDto,
  AutomationPlacementDto,
  AutomationPlacementStepDto,
  AutomationTriggerDto,
  AutomationWireDto,
} from "../bindings/bindings";

let nextId = 1;

function step(over: Partial<AutomationPlacementDto> & { id: number; name: string }): AutomationPlacementDto {
  return {
    actionId: 900 + over.id,
    global: false,
    prompt: "",
    interactive: false,
    reportToTask: false,
    showHistory: true,
    showNotes: true,
    showDecisions: true,
    showComments: true,
    // What core writes at birth: the unnamed way out, and the error one nobody can delete.
    exits: [
      { id: nextId++, name: "完了", outputs: [] },
      { id: nextId++, name: "*", outputs: [] },
    ],
    inputs: [],
    settings: [],
    steps: [],
    ...over,
  };
}

/**
 * A spot that takes the next task — the one that begins a stretch. What makes it one is a
 * `task_take` **output** on a way out, which is where core looks for it.
 */
function taker(id: number, name: string, over: Partial<AutomationPlacementDto> = {}): AutomationPlacementDto {
  const one = step({ id, name, ...over });
  return {
    ...one,
    exits: one.exits.map((exit, nth) =>
      nth === 0 ? { ...exit, outputs: [...exit.outputs, port("task", "task_take")] } : exit,
    ),
  };
}

function port(name: string, kind: AutomationPortDto["kind"], required = true): AutomationPortDto {
  return { name, kind, required };
}

function edge(over: Partial<AutomationEdgeDto> & { id: number; fromId: number }): AutomationEdgeDto {
  return { ends: "go", exitName: "完了", ...over };
}

function wire(over: AutomationWireDto): AutomationWireDto {
  return over;
}

/** One automation, as the picture reads it — the definition the screen fetches, laid out. */
/**
 * An automation's whole picture, started at `entryId` — the box a role's round starts at, which the
 * layout reads the same wherever the picture's start comes from.
 */
function detail({ entryId, ...over }: Partial<AutomationDetailDto> & { entryId?: number } = {}): PicGraph {
  const whole = automationGraph({
    id: 7,
    projectId: 1,
    name: "Morning round",
    notes: "",
    archived: false,
    triggers: [],
    roles: [],
    placements: [],
    edges: [],
    wires: [],
    maxHeadcount: 10,
    maxRunLimit: 100,
    prioritized: false,
    failureValues: [],
    heldBy: [],
    unsaved: false,
    unsavedRoles: [],
    unsavedWhole: false,
    saveBlocks: [],
    ...over,
  })!;
  return { ...whole, entryId };
}

const at = (picture: ReturnType<typeof layOut>, boxId: number) => picture.nodes.find((one) => one.boxId === boxId)!;

type Box = { left: number; right: number; top: number; bottom: number };

/** Where a line's words stand, as wide as the picture guesses them. */
function wordBox(one: PicLine): Box {
  const wide = wordW(edgeWord(one));
  const left = wordLeft(one, wide);
  return { left, right: left + wide, top: one.at.y - 10, bottom: one.at.y + 1 };
}

/** Each straight piece of a line, as the box it spans. */
function pieces(one: PicLine): Box[] {
  return one.points.slice(1).map((to, at) => {
    const from = one.points[at]!;
    return {
      left: Math.min(from.x, to.x),
      right: Math.max(from.x, to.x),
      top: Math.min(from.y, to.y),
      bottom: Math.max(from.y, to.y),
    };
  });
}

/** Whether two boxes share any room. Two that only touch do not, unless `touching` counts them. */
function overlaps(a: Box, b: Box, touching = false): boolean {
  return touching
    ? a.left <= b.right && b.left <= a.right && a.top <= b.bottom && b.top <= a.bottom
    : a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;
}

describe("the picture of an automation", () => {
  it("has nothing to draw for nothing, and for an automation with no steps", () => {
    expect(layOut(null).nodes).toEqual([]);
    expect(layOut(detail()).nodes).toEqual([]);
    expect(layOut(detail()).width).toBe(0);
  });

  it("puts each depth on its own row, in the order the walk reaches them", () => {
    const one = detail({
      entryId: 1,
      placements: [taker(1, "take"), step({ id: 2, name: "work" }), step({ id: 3, name: "check" })],
      edges: [edge({ id: 1, fromId: 1, toId: 2 }), edge({ id: 2, fromId: 2, toId: 3 })],
    });
    const picture = layOut(one);
    expect(at(picture, 1).y).toBeLessThan(at(picture, 2).y);
    expect(at(picture, 2).y).toBeLessThan(at(picture, 3).y);
    expect(at(picture, 1).x).toBe(at(picture, 2).x);
  });

  it("puts what is at the same depth side by side", () => {
    const one = detail({
      entryId: 1,
      placements: [
        // Both ways out hand the task on, so both of what follows are that task's.
        taker(1, "take", {
          exits: [
            { id: 91, name: "yes", outputs: [] },
            { id: 92, name: "no", outputs: [port("task", "task_take")] },
          ],
        }),
        step({ id: 2, name: "left" }),
        step({ id: 3, name: "right" }),
      ],
      edges: [
        edge({ id: 1, fromId: 1, exitName: "yes", toId: 2 }),
        edge({ id: 2, fromId: 1, exitName: "no", toId: 3 }),
      ],
    });
    const picture = layOut(one);
    expect(at(picture, 2).y).toBe(at(picture, 3).y);
    expect(at(picture, 2).x).not.toBe(at(picture, 3).x);
    // Each name is written over its own line's leg across, beside its own leg down, on the side it
    // turns to — not stacked under the step.
    for (const key of ["edge-1", "edge-2"]) {
      const line = picture.lines.find((one) => one.key === key)!;
      const [leg, turn, across] = line.points;
      const toLeft = across!.x < turn!.x;
      expect(line.align).toBe(toLeft ? "end" : "start");
      expect(line.at.x).toBe(leg!.x + (toLeft ? -6 : 6));
      expect(line.at.y).toBeLessThan(turn!.y);
    }
  });

  it("outlines the steps one task is worked by, and starts a new outline at the next taker", () => {
    const one = detail({
      entryId: 1,
      placements: [taker(1, "first"), step({ id: 2, name: "work" }), taker(3, "second")],
      edges: [edge({ id: 1, fromId: 1, toId: 2 }), edge({ id: 2, fromId: 2, toId: 3 })],
    });
    const picture = layOut(one);
    expect(picture.laps.map((lap) => lap.headBoxId)).toEqual([1, 3]);
    // The second taker heads its own stretch, so it is back at the top of one rather than three deep.
    expect(picture.laps[0]!.y + picture.laps[0]!.h).toBeLessThanOrEqual(picture.laps[1]!.y);
    expect(at(picture, 3).y).toBeGreaterThan(at(picture, 2).y);
  });

  it("puts a step one row under the lowest step that leads to it, not the nearest", () => {
    const one = detail({
      entryId: 1,
      placements: [
        taker(1, "take"),
        step({ id: 2, name: "work" }),
        step({ id: 3, name: "check" }),
        step({ id: 4, name: "report" }),
      ],
      edges: [
        edge({ id: 1, fromId: 1, toId: 2 }),
        edge({ id: 2, fromId: 2, toId: 3 }),
        edge({ id: 3, fromId: 3, toId: 4 }),
        // A short way to the same step: the long one decides its row.
        edge({ id: 4, fromId: 2, exitName: "*", toId: 4 }),
      ],
    });
    const picture = layOut(one);
    expect(at(picture, 4).y).toBeGreaterThan(at(picture, 3).y);
  });

  it("does not let a line that goes back push the step it goes to further down", () => {
    const one = detail({
      entryId: 1,
      placements: [taker(1, "take"), step({ id: 2, name: "work" }), step({ id: 3, name: "check" })],
      edges: [
        edge({ id: 1, fromId: 1, toId: 2 }),
        edge({ id: 2, fromId: 2, toId: 3 }),
        edge({ id: 3, fromId: 3, exitName: "*", toId: 2 }),
      ],
    });
    const picture = layOut(one);
    expect(at(picture, 2).y).toBeLessThan(at(picture, 3).y);
    expect(picture.lines.find((line) => line.key === "edge-3")!.back).toBe(true);
  });

  it("leaves out of a task's outline what follows the way out that hands no task on", () => {
    const one = detail({
      entryId: 1,
      placements: [
        taker(1, "take", {
          exits: [
            { id: 91, name: "found", outputs: [] },
            { id: 92, name: "none left", outputs: [] },
          ],
        }),
        step({ id: 2, name: "work" }),
        step({ id: 3, name: "tidy up" }),
      ],
      edges: [
        edge({ id: 1, fromId: 1, exitName: "found", toId: 2 }),
        edge({ id: 2, fromId: 1, exitName: "none left", toId: 3 }),
      ],
    });
    const picture = layOut(one);
    const lap = picture.laps[0]!;
    const inside = (boxId: number) => at(picture, boxId).y + at(picture, boxId).h <= lap.y + lap.h;
    expect(picture.laps.map((one) => one.headBoxId)).toEqual([1]);
    expect(inside(2)).toBe(true);
    expect(inside(3)).toBe(false);
  });

  it("takes no task at a box whose settings keep it off the way out that hands one on (AMB-T-5669)", () => {
    // "File a task", answered to leave the task it files untaken: core says it never leaves by the
    // way out that takes it, so nothing is handed on there however that way out is drawn.
    const filer = (never: string) =>
      step({
        id: 1,
        name: "file one",
        builtin: "make_task",
        neverLeavesBy: never,
        exits: [
          { id: nextId++, name: "made", outputs: [port("task", "task_make")] },
          { id: nextId++, name: "made and taken", outputs: [port("task", "task_take")] },
          { id: nextId++, name: "*", outputs: [] },
        ],
      });
    const untaken = layOut(detail({ entryId: 1, placements: [filer("made and taken")] }));
    expect(untaken.laps, "a stretch was drawn for a task nobody takes").toEqual([]);
    expect(at(untaken, 1).takes, "the box was marked as taking the next task").not.toBe(true);

    const taken = layOut(detail({ entryId: 1, placements: [filer("made")] }));
    expect(taken.laps.map((lap) => lap.headBoxId)).toEqual([1]);
    expect(at(taken, 1).takes).toBe(true);
  });

  it("draws no outline around steps that answer to no task, and still places what nothing reaches", () => {
    const one = detail({
      entryId: 1,
      placements: [step({ id: 1, name: "entry that takes nothing" }), step({ id: 2, name: "stranded" })],
    });
    const picture = layOut(one);
    expect(picture.laps).toEqual([]);
    expect(picture.nodes.map((node) => node.boxId).sort()).toEqual([1, 2]);
  });

  it("ties what comes after a step down its left, and draws no line for what it hands on (AMB-D-1001)", () => {
    const one = detail({
      entryId: 1,
      placements: [
        taker(1, "take", {
          exits: [
            { id: 91, name: "完了", outputs: [port("note", "value")] },
            { id: 92, name: "*", outputs: [] },
          ],
        }),
        step({ id: 2, name: "work", inputs: [port("note", "value")] }),
      ],
      edges: [edge({ id: 1, fromId: 1, toId: 2 })],
      wires: [wire({ id: 1, fromId: 1, fromExitName: "完了", fromPortName: "note", toId: 2, toPortName: "note" })],
    });
    const picture = layOut(one);
    const middle = at(picture, 1).x + at(picture, 1).w / 2;
    // The second box's way out says nothing yet, and hangs as its own dashed line (`AMB-D-1003`).
    expect(picture.lines.map((one) => one.key)).toEqual(["edge-1", "open-2-完了"]);
    expect(picture.lines[0]!.points[0]!.x).toBeLessThan(middle);
  });

  it("sends a line back to a shallower row out to a lane, dashed", () => {
    const one = detail({
      entryId: 1,
      placements: [
        taker(1, "take"),
        step({ id: 2, name: "work" }),
        step({
          id: 3,
          name: "check",
          exits: [
            { id: 93, name: "完了", outputs: [] },
            { id: 94, name: "again", outputs: [] },
          ],
        }),
      ],
      edges: [
        edge({ id: 1, fromId: 1, toId: 2 }),
        edge({ id: 2, fromId: 2, toId: 3 }),
        edge({ id: 3, fromId: 3, exitName: "again", toId: 2 }),
      ],
    });
    const picture = layOut(one);
    const back = picture.lines.find((line) => line.key === "edge-3")!;
    expect(back.back).toBe(true);
    const leftmost = Math.min(...picture.nodes.map((node) => node.x));
    expect(Math.min(...back.points.map((p) => p.x))).toBeLessThan(leftmost);
  });

  it("draws the step that goes on to the next task straight down, outline or no outline", () => {
    const one = detail({
      entryId: 1,
      placements: [taker(1, "first"), step({ id: 2, name: "work" }), taker(3, "second")],
      edges: [edge({ id: 1, fromId: 1, toId: 2 }), edge({ id: 2, fromId: 2, toId: 3 })],
    });
    const picture = layOut(one);
    // Four points is the shape of a line drawn between its own two boxes; an aside one has six.
    expect(picture.lines.find((line) => line.key === "edge-2")!.points).toHaveLength(4);
  });

  it("sends a line that skips a stretch out to a lane, and leaves it solid", () => {
    const one = detail({
      entryId: 1,
      placements: [
        taker(1, "first"),
        step({ id: 2, name: "work" }),
        taker(3, "second"),
        step({ id: 4, name: "check" }),
        taker(5, "third"),
      ],
      edges: [
        edge({ id: 1, fromId: 1, toId: 2 }),
        edge({ id: 2, fromId: 2, toId: 3 }),
        edge({ id: 3, fromId: 3, toId: 4 }),
        edge({ id: 4, fromId: 4, toId: 5 }),
        // Past the whole of the second stretch: forward, and no neighbour.
        edge({ id: 5, fromId: 2, exitName: "*", toId: 5 }),
      ],
    });
    const picture = layOut(one);
    const across = picture.lines.find((line) => line.key === "edge-5")!;
    expect(across.back).toBe(false);
    const leftmost = Math.min(...picture.nodes.map((node) => node.x));
    expect(Math.min(...across.points.map((p) => p.x))).toBeLessThan(leftmost);
  });

  it("joins two lines from one margin into the same box into one line, with one arrowhead", () => {
    const one = detail({
      entryId: 1,
      placements: [
        taker(1, "take", {
          exits: [
            { id: 91, name: "a", outputs: [] },
            { id: 92, name: "b", outputs: [] },
          ],
        }),
        step({ id: 2, name: "work" }),
        step({ id: 3, name: "check" }),
        step({ id: 4, name: "close" }),
      ],
      edges: [
        edge({ id: 1, fromId: 1, exitName: "a", toId: 2 }),
        edge({ id: 2, fromId: 2, toId: 3 }),
        edge({ id: 3, fromId: 3, toId: 4 }),
        edge({ id: 4, fromId: 4, toId: 2 }),
        edge({ id: 5, fromId: 3, exitName: "*", toId: 2 }),
      ],
    });
    const picture = layOut(one);
    const line = (key: string) => picture.lines.find((one) => one.key === key)!;
    const laneX = (key: string) => Math.min(...line(key).points.map((p) => p.x));
    const into = picture.lines.find((one) => one.key.startsWith("into-") && one.joins !== true)!;
    // On one lane, each ending there without an arrowhead, and one line on from there into the box.
    expect(laneX("edge-4")).toBe(laneX("edge-5"));
    expect(line("edge-4").joins).toBe(true);
    expect(line("edge-5").joins).toBe(true);
    expect(into.joins).toBeUndefined();
    expect(into.points[0]!.x).toBe(line("edge-4").points.slice(-1)[0]!.x);
    const work = picture.nodes.find((one) => one.boxId === 2)!;
    expect(into.points.slice(-1)[0]!.y).toBe(work.y);
    // Each edge ends where it reaches the lane. The lane is drawn a piece per stretch between two
    // joinings, so neither lies over the other: the piece from the one further out runs to where the
    // nearer joins, and the one from there on to the line into the box.
    const [far, near] = [line("edge-4"), line("edge-5")].sort((a, b) => b.points[1]!.y - a.points[1]!.y);
    const piece = (edge: PicLine) =>
      picture.lines.find(
        (one) => one.joins === true && one.carries !== undefined && one.points[0]!.y === edge.points.slice(-1)[0]!.y,
      )!;
    expect(piece(far!).points.slice(-1)[0]!.y).toBe(near!.points.slice(-1)[0]!.y);
    expect(piece(near!).points.slice(-1)[0]!.y).toBe(into.points[0]!.y);
    // What each piece carries: the line further out goes on along the nearer one's piece.
    const id = (edge: PicLine) => Number(edge.key.slice("edge-".length));
    expect(piece(far!).carries).toEqual([id(far!)]);
    expect([...piece(near!).carries!].sort()).toEqual([id(far!), id(near!)].sort());
    expect([...into.carries!].sort()).toEqual([4, 5]);
  });

  it("gives two lines crossing the same rows into different boxes a lane each, or a margin each", () => {
    const one = detail({
      entryId: 1,
      placements: [
        taker(1, "take"),
        step({ id: 2, name: "work" }),
        step({ id: 3, name: "check", exits: [{ id: 31, name: "again", outputs: [] }] }),
        step({ id: 4, name: "close", exits: [{ id: 41, name: "again", outputs: [] }] }),
      ],
      edges: [
        edge({ id: 1, fromId: 1, toId: 2 }),
        edge({ id: 2, fromId: 2, toId: 3 }),
        edge({ id: 3, fromId: 3, toId: 4 }),
        edge({ id: 4, fromId: 3, exitName: "again", toId: 1 }),
        edge({ id: 5, fromId: 4, exitName: "again", toId: 2 }),
      ],
    });
    const picture = layOut(one);
    const lane = (key: string) => picture.lines.find((line) => line.key === key)!.points[2]!.x;
    expect(lane("edge-4")).not.toBe(lane("edge-5"));
  });

  it("keeps lines that go back apart, the longest outermost and each into its own place", () => {
    const again = (id: number) => [
      { id, name: "完了", outputs: [] },
      { id: id + 1, name: "again", outputs: [] },
      { id: id + 2, name: "*", outputs: [] },
    ];
    // Two lines back into the third step and one back to the top — the shape a development loop takes.
    const one = detail({
      entryId: 1,
      placements: [
        taker(1, "take"),
        step({ id: 2, name: "plan" }),
        step({ id: 3, name: "build" }),
        step({ id: 4, name: "check", exits: again(100) }),
        step({ id: 5, name: "review", exits: again(110) }),
        step({ id: 6, name: "merge" }),
        step({ id: 7, name: "close", exits: again(120) }),
      ],
      edges: [
        edge({ id: 1, fromId: 1, toId: 2 }),
        edge({ id: 2, fromId: 2, toId: 3 }),
        edge({ id: 3, fromId: 3, toId: 4 }),
        edge({ id: 4, fromId: 4, toId: 5 }),
        edge({ id: 5, fromId: 5, toId: 6 }),
        edge({ id: 6, fromId: 6, toId: 7 }),
        edge({ id: 7, fromId: 4, exitName: "again", toId: 3 }),
        edge({ id: 8, fromId: 5, exitName: "again", toId: 3 }),
        edge({ id: 9, fromId: 7, exitName: "again", toId: 1 }),
      ],
    });
    const picture = layOut(one);
    const line = (key: string) => picture.lines.find((one) => one.key === key)!;
    const lane = (key: string) => line(key).points[2]!.x;
    // The two back into the third step share a lane; the one past every row stands outside it, so
    // neither crosses it.
    expect(lane("edge-7")).toBe(lane("edge-8"));
    expect(lane("edge-9")).toBeLessThan(lane("edge-8"));
    // Into the third step, two lines: the one the two back join into, and the one from the row
    // above. Each lands on a place of its own, and turns down at a height of its own.
    const joined = picture.lines.find(
      (one) =>
        one.key.startsWith("into-") && one.points.slice(-1)[0]!.y === picture.nodes.find((box) => box.boxId === 3)!.y,
    )!;
    const into = [joined, line("edge-2")].map((one) => one.points.slice(-2));
    expect(new Set(into.map(([, foot]) => foot!.x)).size).toBe(2);
    expect(new Set(into.map(([turn]) => turn!.y)).size).toBe(2);
  });

  it("writes the name of a line in the margin over the leg it leaves its box by, beside that box", () => {
    const one = detail({
      entryId: 1,
      placements: [
        taker(1, "take"),
        step({ id: 2, name: "work" }),
        step({
          id: 3,
          name: "check",
          exits: [
            { id: 93, name: "again", outputs: [] },
            { id: 94, name: "*", outputs: [] },
          ],
        }),
      ],
      edges: [
        edge({ id: 1, fromId: 1, toId: 2 }),
        edge({ id: 2, fromId: 2, toId: 3 }),
        edge({ id: 3, fromId: 3, exitName: "again", toId: 2 }),
        edge({ id: 4, fromId: 3, exitName: "*", toId: 1 }),
      ],
    });
    const picture = layOut(one);
    const line = (key: string) => picture.lines.find((one) => one.key === key)!;
    const laneX = (key: string) => Math.min(...line(key).points.map((p) => p.x));
    const check = picture.nodes.find((one) => one.boxId === 3)!;
    const [inner, outer] = [line("edge-3"), line("edge-4")];
    expect(inner.align).toBe("end");
    // Just left of the box it leaves, and over the leg that runs from there out to its lane.
    expect(inner.at.x).toBeLessThan(check.x);
    expect(check.x - inner.at.x).toBeLessThanOrEqual(14);
    expect(inner.at.y).toBeGreaterThan(check.y + check.h);
    expect(inner.at.y).toBeLessThan(inner.points[1]!.y);
    // Each over its own leg, a row of words apart, the inner line's on top (`AMB-T-5824`).
    expect(outer.points[1]!.y - inner.points[1]!.y).toBe(15);
    expect(outer.at.y).toBe(inner.at.y + 15);
    expect(outer.at.y).toBeGreaterThan(inner.points[1]!.y);
    expect(outer.at.y).toBeLessThan(outer.points[1]!.y);
    // Every lane stands past both names, so none of them crosses one.
    const left = wordBox(outer).left;
    expect(laneX("edge-3")).toBeLessThan(left);
    expect(laneX("edge-4")).toBeLessThan(left);
    // The outline stands past the names too, and the picture keeps the room for them.
    expect(picture.laps[0]!.x).toBeLessThan(left);
    expect(picture.laps[0]!.x).toBeGreaterThan(laneX("edge-3"));
    expect(Math.min(...picture.laps.map((lap) => lap.x))).toBe(Math.max(...picture.laps.map((lap) => lap.x)));
    expect(laneX("edge-4")).toBeGreaterThanOrEqual(0);
  });

  it("writes the names of lines in the margin by their own rows, not in one column", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          taker(1, "take"),
          step({
            id: 2,
            name: "a",
            exits: [
              { id: 21, name: "skip", outputs: [] },
              { id: 22, name: "完了", outputs: [] },
            ],
          }),
          step({ id: 3, name: "b" }),
          step({ id: 4, name: "c" }),
          step({ id: 5, name: "d", exits: [{ id: 51, name: "again", outputs: [] }] }),
        ],
        edges: [
          edge({ id: 1, fromId: 1, toId: 2 }),
          edge({ id: 2, fromId: 2, exitName: "完了", toId: 3 }),
          edge({ id: 3, fromId: 3, toId: 4 }),
          edge({ id: 4, fromId: 4, toId: 5 }),
          edge({ id: 5, fromId: 2, exitName: "skip", toId: 4 }),
          edge({ id: 6, fromId: 5, exitName: "again", toId: 2 }),
        ],
      }),
    );
    const line = (key: string) => picture.lines.find((one) => one.key === key)!;
    const box = (id: number) => picture.nodes.find((one) => one.boxId === id)!;
    for (const [key, id] of [
      ["edge-5", 2],
      ["edge-6", 5],
    ] as const) {
      expect(line(key).at.y).toBeGreaterThan(box(id).y + box(id).h);
      expect(line(key).at.y).toBeLessThan(box(id).y + box(id).h + 20);
      expect(line(key).at.x).toBeLessThan(box(id).x);
      expect(box(id).x - line(key).at.x).toBeLessThanOrEqual(14);
    }
  });

  it("sends a line out of a box on the right of its row to the right margin, its name beside that box", () => {
    const two = [
      { id: 21, name: "a", outputs: [] },
      { id: 22, name: "b", outputs: [] },
    ];
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          taker(1, "take"),
          step({ id: 2, name: "split", exits: two }),
          step({ id: 3, name: "left", exits: [{ id: 31, name: "again", outputs: [] }] }),
          step({ id: 4, name: "right", exits: [{ id: 41, name: "retry", outputs: [] }] }),
        ],
        edges: [
          edge({ id: 1, fromId: 1, toId: 2 }),
          edge({ id: 2, fromId: 2, exitName: "a", toId: 3 }),
          edge({ id: 3, fromId: 2, exitName: "b", toId: 4 }),
          edge({ id: 4, fromId: 3, exitName: "again", toId: 2 }),
          edge({ id: 5, fromId: 4, exitName: "retry", toId: 1 }),
        ],
      }),
    );
    const line = (key: string) => picture.lines.find((one) => one.key === key)!;
    const [left, right] = [3, 4].map((id) => picture.nodes.find((one) => one.boxId === id)!);
    expect(left!.y).toBe(right!.y);
    // The right box's line goes right, not under the box beside it, and its name stands just right
    // of it.
    expect(line("edge-5").points[2]!.x).toBeGreaterThan(right!.x + right!.w);
    expect(line("edge-5").align).toBe("start");
    expect(line("edge-5").at.x).toBeGreaterThan(right!.x + right!.w);
    expect(line("edge-5").at.x - (right!.x + right!.w)).toBeLessThanOrEqual(14);
    // The left box's stands just left of the row.
    expect(line("edge-4").at.x).toBeLessThan(left!.x);
    expect(left!.x - line("edge-4").at.x).toBeLessThanOrEqual(14);
  });

  it("writes the name of a line going back by the box it leaves, not halfway up its lane", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          taker(1, "take"),
          step({ id: 2, name: "a" }),
          step({ id: 3, name: "b" }),
          step({ id: 4, name: "c" }),
          step({ id: 5, name: "d" }),
        ],
        edges: [
          edge({ id: 1, fromId: 1, toId: 2 }),
          edge({ id: 2, fromId: 2, toId: 3 }),
          edge({ id: 3, fromId: 3, toId: 4 }),
          edge({ id: 4, fromId: 4, toId: 5 }),
          edge({ id: 5, fromId: 5, exitName: "again", toId: 1 }),
        ],
      }),
    );
    const back = picture.lines.find((one) => one.key === "edge-5")!;
    const from = picture.nodes.find((one) => one.boxId === 5)!;
    const over = picture.nodes.find((one) => one.boxId === 4)!;
    // Under the box it leaves, and below every other box it runs past.
    expect(back.at.y).toBeGreaterThan(from.y + from.h);
    expect(back.at.y).toBeLessThan(from.y + from.h + 30);
    expect(back.at.y).toBeGreaterThan(over.y + over.h);
  });

  it("ends the word over the box that takes the task short of where a line in from the right margin lands", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          taker(1, "take"),
          step({
            id: 2,
            name: "split",
            exits: [
              { id: 21, name: "a", outputs: [] },
              { id: 22, name: "b", outputs: [] },
            ],
          }),
          step({ id: 3, name: "left" }),
          step({ id: 4, name: "right", exits: [{ id: 41, name: "retry", outputs: [] }] }),
        ],
        edges: [
          edge({ id: 1, fromId: 1, toId: 2 }),
          edge({ id: 2, fromId: 2, exitName: "a", toId: 3 }),
          edge({ id: 3, fromId: 2, exitName: "b", toId: 4 }),
          edge({ id: 5, fromId: 4, exitName: "retry", toId: 1 }),
        ],
      }),
    );
    const take = at(picture, 1);
    const back = picture.lines.find((one) => one.key === "edge-5")!;
    const head = back.points[back.points.length - 1]!;
    expect(head.y).toBe(take.y);
    // The arrowhead is six times as wide as its line, 15 on a lit one: its left edge still stands
    // clear of the word's end.
    expect(head.x - 15 / 2).toBeGreaterThan(take.x + take.w - TAKES_INSET);
  });

  it("gives two lines leaving one box for the margin a leg each", () => {
    const one = detail({
      entryId: 1,
      placements: [
        taker(1, "take"),
        step({ id: 2, name: "work" }),
        step({
          id: 3,
          name: "check",
          exits: [
            { id: 93, name: "again", outputs: [] },
            { id: 94, name: "*", outputs: [] },
          ],
        }),
      ],
      edges: [
        edge({ id: 1, fromId: 1, toId: 2 }),
        edge({ id: 2, fromId: 2, toId: 3 }),
        edge({ id: 3, fromId: 3, exitName: "again", toId: 2 }),
        edge({ id: 4, fromId: 3, exitName: "*", toId: 1 }),
      ],
    });
    const picture = layOut(one);
    const leg = (key: string) => picture.lines.find((one) => one.key === key)!.points.slice(0, 3);
    const [inner, outer] = [leg("edge-3"), leg("edge-4")];
    // Tied at two places, and the one going further out turns lower and from further right.
    expect(inner[0]!.x).toBeLessThan(outer[0]!.x);
    expect(inner[1]!.y).toBeLessThan(outer[1]!.y);
  });

  describe("a loop of eighteen boxes, lines going back into one box from three rows (AMB-T-5824)", () => {
    // Take a task, cut a worktree, read, build, look at the screen, review, merge — and back to
    // building from each of the last three. Merging leaves by two ways out back into building.
    const ways = (...names: string[]) => [
      { id: nextId++, name: "完了", outputs: [] },
      { id: nextId++, name: "*", outputs: [] },
      ...names.map((name) => ({ id: nextId++, name, outputs: [] })),
    ];
    const names: [number, string, string[]][] = [
      [2, "worktree を切る", ["既にある"]],
      [3, "文脈を読む", ["大きすぎる"]],
      [4, "実装する", ["作るものが無い", "画面の確認が要る", "直すものが無い"]],
      [5, "画面を確かめる", ["直すところあり"]],
      [6, "レビューする", ["直すところあり"]],
      [7, "PR を作ってマージする", ["CI が赤", "main が赤", "CI の不調"]],
      [8, "起票することを集める", ["起票することが無い"]],
      [9, "日本語を点検する", []],
      [10, "作成を終える", []],
      [11, "タスクを閉じる", []],
      [12, "worktree を畳む", ["未マージ"]],
      [13, "worktree を畳む", ["未マージ"]],
      [14, "起票案を作る", []],
      [15, "起票する", ["起票なし"]],
      [16, "追跡外を直す", []],
      [17, "待つ", []],
      [18, "作業場所を判定する", ["git の外"]],
    ];
    const lines: [number, string, number | "done" | "halt"][] = [
      [1, "着手した", 18],
      [2, "完了", 3],
      [2, "既にある", 13],
      [13, "完了", 2],
      [13, "未マージ", "halt"],
      [3, "完了", 4],
      [3, "大きすぎる", 12],
      [4, "完了", 6],
      [4, "作るものが無い", 12],
      [4, "画面の確認が要る", 5],
      [5, "完了", 6],
      [5, "直すところあり", 4],
      [6, "完了", 7],
      [6, "直すところあり", 4],
      [7, "完了", 12],
      [7, "CI が赤", 4],
      [8, "完了", 14],
      [8, "起票することが無い", 11],
      [9, "完了", 10],
      [10, "完了", 11],
      [11, "完了", 1],
      [12, "完了", 8],
      [12, "未マージ", 7],
      [14, "完了", 15],
      [15, "完了", 9],
      [15, "起票なし", 11],
      [16, "完了", 8],
      [7, "main が赤", 4],
      [7, "CI の不調", 17],
      [17, "完了", 7],
      [4, "直すものが無い", 7],
      [18, "完了", 2],
      [18, "git の外", 16],
    ];
    const loop = detail({
      entryId: 1,
      placements: [
        step({
          id: 1,
          name: "タスクに着手する",
          exits: [
            { id: nextId++, name: "着手した", outputs: [port("タスク", "task_take")] },
            { id: nextId++, name: "*", outputs: [] },
          ],
        }),
        ...names.map(([id, name, more]) => step({ id, name, exits: ways(...more) })),
      ],
      edges: lines.map(([fromId, exitName, to], nth) =>
        typeof to === "number"
          ? edge({ id: nth + 1, fromId, exitName, toId: to })
          : edge({ id: nth + 1, fromId, exitName, ends: to }),
      ),
    });
    const picture = layOut(loop);
    const idOf = (fromId: number, exitName: string) =>
      lines.findIndex(([from, name]) => from === fromId && name === exitName) + 1;
    const line = (fromId: number, exitName: string) =>
      picture.lines.find((one) => one.key === `edge-${idOf(fromId, exitName)}`)!;
    const named = picture.lines.filter((one) => edgeWord(one) !== "");
    const level = picture.lines.flatMap((one) =>
      pieces(one)
        .filter((seg) => seg.top === seg.bottom && seg.left !== seg.right)
        .map((seg) => ({ ...seg, key: one.key, y: seg.top })),
    );

    it("writes no name over another", () => {
      for (const one of named) {
        for (const other of named) {
          if (one === other) continue;
          expect(overlaps(wordBox(one), wordBox(other)), `${edgeWord(one)} / ${edgeWord(other)}`).toBe(false);
        }
      }
    });

    it("runs no line across a name", () => {
      for (const one of named) {
        const box = wordBox(one);
        const across = level.filter((seg) => overlaps(seg, box));
        expect(
          across.map((seg) => seg.key),
          edgeWord(one),
        ).toEqual([]);
      }
    });

    it("lays no two lines over each other along a level stretch", () => {
      for (const one of level) {
        const over = level.filter(
          (other) => other.key !== one.key && other.y === one.y && other.left < one.right && one.left < other.right,
        );
        expect(
          over.map((other) => other.key),
          one.key,
        ).toEqual([]);
      }
    });

    it("gives the two ways out of merging back into building a leg each, its name over it", () => {
      const [red, main] = [line(7, "CI が赤"), line(7, "main が赤")].sort((a, b) => a.points[1]!.y - b.points[1]!.y);
      expect(main!.points[1]!.y - red!.points[1]!.y).toBe(15);
      expect(red!.at.y).toBeLessThan(red!.points[1]!.y);
      expect(main!.at.y).toBeLessThan(main!.points[1]!.y);
      expect(main!.at.y).toBeGreaterThan(red!.points[1]!.y);
    });

    it("carries the way of the lower one on along the lane into building, and no other box's leg", () => {
      const id = idOf(7, "main が赤");
      const build = at(picture, 4);
      const lit = picture.lines.filter((one) => one.carries?.includes(id));
      expect(lit.every((one) => !one.key.startsWith("edge-"))).toBe(true);
      // From where its own leg reaches the lane, piece by piece, into building's top.
      let from = line(7, "main が赤").points.slice(-1)[0]!;
      for (;;) {
        const next = lit.find((one) => one.points[0]!.x === from.x && one.points[0]!.y === from.y);
        expect(next, `from ${from.x},${from.y}`).toBeDefined();
        from = next!.points.slice(-1)[0]!;
        if (next!.joins !== true) break;
      }
      expect(from.y).toBe(build.y);
      expect(from.x).toBeGreaterThanOrEqual(build.x);
      // The other way out's leg is not one of them.
      const other = idOf(7, "CI が赤");
      expect(lit.some((one) => one.carries!.length === 1 && one.carries![0] === other)).toBe(false);
    });
  });

  it("turns two ways out into the box under at heights of their own, each name beside its own leg (AMB-T-5824)", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          taker(1, "タスクに着手する"),
          step({
            id: 2,
            name: "PR を作ってマージする",
            exits: [
              { id: 70, name: "完了", outputs: [] },
              { id: 71, name: "*", outputs: [] },
              { id: 72, name: "CI が赤", outputs: [] },
              { id: 73, name: "main が赤", outputs: [] },
            ],
          }),
          step({ id: 3, name: "実装する" }),
          step({ id: 4, name: "タスクを閉じる" }),
        ],
        edges: [
          edge({ id: 1, fromId: 1, toId: 2 }),
          edge({ id: 2, fromId: 2, exitName: "CI が赤", toId: 3 }),
          edge({ id: 3, fromId: 2, exitName: "main が赤", toId: 3 }),
          edge({ id: 4, fromId: 2, toId: 4 }),
          edge({ id: 5, fromId: 3, toId: 2 }),
        ],
      }),
    );
    expect(at(picture, 3).y).toBe(at(picture, 4).y);
    const down = ["edge-2", "edge-3", "edge-4"].map((key) => picture.lines.find((one) => one.key === key)!);
    // Each leaves by a leg of its own, and the two into the same box turn across a row of words apart.
    expect(new Set(down.map((one) => one.points[0]!.x)).size).toBe(3);
    const [red, main] = [down[0]!, down[1]!];
    expect(Math.abs(red.points[1]!.y - main.points[1]!.y)).toBe(15);
    const level = down.map((one) => ({
      key: one.key,
      y: one.points[1]!.y,
      left: Math.min(one.points[1]!.x, one.points[2]!.x),
      right: Math.max(one.points[1]!.x, one.points[2]!.x),
    }));
    for (const one of level) {
      const over = level.filter(
        (other) => other.key !== one.key && other.y === one.y && other.left < one.right && one.left < other.right,
      );
      expect(
        over.map((other) => other.key),
        one.key,
      ).toEqual([]);
      // No leg across runs over another line's leg down.
      for (const other of down) {
        if (other.key === one.key) continue;
        const x = other.points[0]!.x;
        expect(x > one.left && x < one.right && other.points[1]!.y > one.y, `${one.key} / ${other.key}`).toBe(false);
      }
    }
    // Each name stands over its own turn, beside its own leg, and no two lie over each other.
    const boxes = down.map((one) => {
      expect(Math.abs(one.at.x - one.points[0]!.x)).toBe(6);
      expect(one.at.y).toBeLessThan(one.points[1]!.y);
      return wordBox(one);
    });
    for (const [nth, a] of boxes.entries()) {
      for (const b of boxes.slice(nth + 1)) {
        expect(overlaps(a, b)).toBe(false);
      }
      for (const one of level) {
        expect(overlaps({ ...one, top: one.y, bottom: one.y }, a), `${nth} / ${one.key}`).toBe(false);
      }
    }
  });

  it("turns lines down from two boxes of one row at heights of their own where their legs across meet (AMB-T-5857)", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          taker(1, "take", {
            exits: [
              { id: 91, name: "yes", outputs: [] },
              { id: 92, name: "no", outputs: [port("task", "task_take")] },
            ],
          }),
          step({
            id: 2,
            name: "left",
            exits: [
              { id: 81, name: "a", outputs: [] },
              { id: 82, name: "b", outputs: [] },
              { id: 83, name: "*", outputs: [] },
            ],
          }),
          step({ id: 3, name: "right" }),
          step({ id: 4, name: "under left" }),
          step({ id: 5, name: "under right" }),
        ],
        edges: [
          edge({ id: 1, fromId: 1, exitName: "yes", toId: 2 }),
          edge({ id: 2, fromId: 1, exitName: "no", toId: 3 }),
          edge({ id: 3, fromId: 2, exitName: "a", toId: 4 }),
          edge({ id: 4, fromId: 2, exitName: "b", toId: 5 }),
          edge({ id: 5, fromId: 3, toId: 4 }),
        ],
      }),
    );
    expect(at(picture, 2).y).toBe(at(picture, 3).y);
    expect(at(picture, 4).y).toBe(at(picture, 5).y);
    const down = ["edge-3", "edge-4", "edge-5"].map((key) => picture.lines.find((one) => one.key === key)!);
    const level = down
      .filter((one) => one.points.length === 4)
      .map((one) => ({
        key: one.key,
        y: one.points[1]!.y,
        left: Math.min(one.points[1]!.x, one.points[2]!.x),
        right: Math.max(one.points[1]!.x, one.points[2]!.x),
      }));
    // The one from the left box out to the right and the one from the right box back to the left
    // run across each other's way.
    const [out, back] = [level.find((one) => one.key === "edge-4")!, level.find((one) => one.key === "edge-5")!];
    expect(out.left < back.right && back.left < out.right).toBe(true);
    for (const one of level) {
      const over = level.filter(
        (other) => other.key !== one.key && other.y === one.y && other.left < one.right && one.left < other.right,
      );
      expect(
        over.map((other) => other.key),
        one.key,
      ).toEqual([]);
    }
    // The row under stands lower by the height the lower one turns at, so it still turns over it.
    for (const one of down) expect(one.points[1]!.y).toBeLessThan(at(picture, 4).y);
  });

  it("turns a line down to the box on the right under the names of the lines that go nowhere beside it", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          taker(1, "タスクに着手する"),
          step({
            id: 2,
            name: "PR を作ってマージする",
            exits: [
              { id: 70, name: "完了", outputs: [] },
              { id: 71, name: "*", outputs: [] },
              { id: 72, name: "main が赤", outputs: [] },
              { id: 73, name: "CI が赤", outputs: [] },
              { id: 74, name: "CI の不調", outputs: [] },
            ],
          }),
          step({ id: 3, name: "タスクを閉じる" }),
          step({ id: 4, name: "CI を直す" }),
        ],
        edges: [
          edge({ id: 1, fromId: 1, toId: 2 }),
          edge({ id: 2, fromId: 2, toId: 3 }),
          edge({ id: 3, fromId: 2, exitName: "main が赤", ends: "halt" }),
          edge({ id: 4, fromId: 2, exitName: "CI が赤", ends: "halt" }),
          edge({ id: 5, fromId: 2, exitName: "CI の不調", toId: 4 }),
        ],
      }),
    );
    const line = (key: string) => picture.lines.find((one) => one.key === key)!;
    const right = line("edge-5");
    const [sx, turn, tx] = [right.points[0]!.x, right.points[1]!.y, right.points[2]!.x];
    expect(tx).toBeGreaterThan(sx);
    const name = wordBox(right);
    for (const key of ["edge-3", "edge-4"]) {
      const nowhere = line(key);
      const x = nowhere.points[0]!.x;
      // Its leg across runs under the line that goes nowhere, and under that line's name.
      expect(x > sx && x < tx && nowhere.points[1]!.y >= turn, key).toBe(false);
      const hung = wordBox(nowhere);
      expect(hung.bottom, key).toBeLessThan(turn);
      // Its own name lies over neither the line that goes nowhere nor that line's name.
      expect(x > name.left && x < name.right && nowhere.points[1]!.y > name.top, key).toBe(false);
      expect(overlaps(hung, name), key).toBe(false);
    }
    // Nor does its leg down into the box on the right run through a name that goes nowhere.
    for (const key of ["edge-3", "edge-4"]) {
      const hung = wordBox(line(key));
      expect(tx > hung.left && tx < hung.right && hung.bottom > turn, key).toBe(false);
    }
  });

  it("draws the error way out only where somebody drew a line from it — the legend says the rest", () => {
    const steps = [taker(1, "take"), step({ id: 2, name: "work" })];
    const plain = layOut(
      detail({
        entryId: 1,
        placements: steps,
        edges: [edge({ id: 1, fromId: 1, toId: 2 })],
      }),
    );
    expect(plain.lines.filter((line) => line.exitName === "*")).toEqual([]);
    expect(plain.inserts.map((one) => one.edgeId)).toEqual([1]);

    const changed = layOut(
      detail({
        entryId: 1,
        placements: steps,
        edges: [edge({ id: 1, fromId: 1, toId: 2 }), edge({ id: 2, fromId: 1, exitName: "*", ends: "halt" })],
      }),
    );
    const error = changed.lines.filter((line) => line.exitName === "*");
    expect(error.map((line) => line.key)).toEqual(["edge-2"]);
    expect(error[0]!.ends).toBe("halt");
    expect(error[0]!.tone).toBe("error");
  });

  it("hangs a way out that names no step below the step it leaves, and marks how it ends", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [taker(1, "take")],
        edges: [edge({ id: 1, fromId: 1, ends: "done" })],
      }),
    );
    const line = picture.lines[0]!;
    expect(line.ends).toBe("done");
    expect(line.points).toHaveLength(2);
    expect(line.points[1]!.y).toBeGreaterThan(at(picture, 1).y + at(picture, 1).h);
    // The way out and its ending are written under the foot of the stub, starting at the stub.
    expect(line.at.y).toBeGreaterThan(line.points[1]!.y);
    expect(line.align).toBe("start");
    expect(Math.abs(line.at.x - line.points[1]!.x)).toBeLessThan(10);
  });

  it("writes the endings of two ways out that go nowhere on rows of their own", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          taker(1, "take", {
            exits: [
              { id: 91, name: "完了", outputs: [port("task", "task_take")] },
              { id: 92, name: "*", outputs: [] },
            ],
          }),
        ],
        edges: [edge({ id: 1, fromId: 1, ends: "done" }), edge({ id: 2, fromId: 1, exitName: "*", ends: "halt" })],
      }),
    );
    const [left, right] = [...picture.lines].sort((a, b) => a.points[0]!.x - b.points[0]!.x);
    // The one on the left runs further down, so its words pass under the shorter one's foot.
    expect(left!.points[1]!.y).toBeGreaterThan(right!.at.y);
    expect(left!.at.y).toBeGreaterThan(right!.at.y);
  });

  it("is wide enough to hold the words of a way out that goes nowhere, off the last box", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          step({
            id: 1,
            name: "build",
            exits: [
              { id: 91, name: "完了", outputs: [] },
              { id: 92, name: "画面の確認が要る", outputs: [] },
              { id: 93, name: "*", outputs: [] },
            ],
          }),
          step({ id: 2, name: "work" }),
        ],
        // Hung second along the box, so its words start well to the right of the box's left side.
        edges: [
          edge({ id: 1, fromId: 1, toId: 2 }),
          edge({ id: 2, fromId: 1, exitName: "画面の確認が要る", ends: "done" }),
        ],
      }),
    );
    const line = picture.lines.find((one) => one.exitName === "画面の確認が要る")!;
    // The way out and where the run goes after it, both: the ending is the half that got cut.
    const words = edgeWord(line);
    expect(words.length).toBeGreaterThan("画面の確認が要る".length);
    expect(line.at.x + wordW(words)).toBeLessThanOrEqual(picture.width);
  });

  it("ties a named way out first when the ways out before it have no line", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          taker(1, "take", {
            exits: [
              { id: 90, name: "完了", outputs: [] },
              { id: 91, name: "*", outputs: [] },
              { id: 92, name: "found", outputs: [port("task", "task_take")] },
            ],
          }),
          step({ id: 2, name: "work" }),
        ],
        edges: [edge({ id: 1, fromId: 1, exitName: "found", toId: 2 })],
      }),
    );
    const line = picture.lines.find((one) => one.key === "edge-1")!;
    const box = at(picture, 1);
    // Where the first way out is tied, as the line into the next step is tied to that one.
    expect(line.points[0]!.x - box.x).toBe(line.points[3]!.x - at(picture, 2).x);
  });

  it("writes the name of a second line down to a neighbour in a row of its own, past the end it turns to", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          taker(1, "take", {
            exits: [
              { id: 90, name: "完了", outputs: [port("task", "task_take")] },
              { id: 91, name: "*", outputs: [] },
              { id: 92, name: "やり直す", outputs: [] },
            ],
          }),
          step({ id: 2, name: "work" }),
        ],
        edges: [edge({ id: 1, fromId: 1, toId: 2 }), edge({ id: 2, fromId: 1, exitName: "やり直す", toId: 2 })],
      }),
    );
    const first = picture.lines.find((one) => one.key === "edge-1")!;
    const second = picture.lines.find((one) => one.key === "edge-2")!;
    // The first goes straight down; the second's leg across is shorter than its name, and turns a row
    // of words under the first's.
    expect(second.points[1]!.y - first.points[1]!.y).toBe(15);
    expect(second.align).toBe("end");
    expect(second.at.x).toBeLessThan(Math.min(second.points[1]!.x, second.points[2]!.x));
    expect(second.at.y).toBeLessThan(second.points[1]!.y);
    expect(second.at.y).toBeGreaterThan(first.points[1]!.y);
    expect(first.at.y).toBeLessThan(first.points[1]!.y);
  });

  it("writes the names of two lines down too short for them each in a row of its own, over no line (AMB-T-5856)", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          taker(1, "take", {
            exits: [
              { id: 90, name: "完了", outputs: [port("task", "task_take")] },
              { id: 91, name: "*", outputs: [] },
              { id: 92, name: "やり直す", outputs: [] },
              { id: 93, name: "もう一度やり直す", outputs: [] },
            ],
          }),
          step({ id: 2, name: "work" }),
        ],
        edges: [
          edge({ id: 1, fromId: 1, toId: 2 }),
          edge({ id: 2, fromId: 1, exitName: "やり直す", toId: 2 }),
          edge({ id: 3, fromId: 1, exitName: "もう一度やり直す", toId: 2 }),
        ],
      }),
    );
    const down = ["edge-1", "edge-2", "edge-3"].map((key) => picture.lines.find((one) => one.key === key)!);
    expect(down.map((one) => one.points[1]!.y - down[0]!.points[1]!.y)).toEqual([0, 15, 30]);
    const boxes = down.map((one) => {
      expect(one.align).toBe("end");
      expect(one.at.y).toBeLessThan(one.points[1]!.y);
      return { key: one.key, ...wordBox(one) };
    });
    const lap = picture.laps[0]!;
    for (const [nth, a] of boxes.entries()) {
      // The outline round the stretch reaches past the name, so its edge does not run through it.
      expect(a.left, a.key).toBeGreaterThan(lap.x);
      for (const b of boxes.slice(nth + 1)) {
        expect(overlaps(a, b)).toBe(false);
      }
      // No piece of any of the lines runs through a name.
      for (const one of down) {
        for (const piece of pieces(one)) expect(overlaps(piece, a, true), `${a.key} / ${one.key}`).toBe(false);
      }
    }
  });

  it("writes the name of a line down under its box after one down to the column on its left in a row of its own, over no line", () => {
    // The last one is longer than a column is across, and ran over the leg into the column on the left.
    for (const word of [
      "やり直す",
      "もう一度はじめからやり直す",
      "もう一度はじめからやり直すもう一度はじめからやり直す",
    ]) {
      const picture = layOut(
        detail({
          entryId: 1,
          placements: [
            taker(1, "take"),
            step({
              id: 2,
              name: "work",
              exits: [
                { id: 90, name: "完了", outputs: [] },
                { id: 91, name: "*", outputs: [] },
                { id: 92, name: "左の列へ下りる", outputs: [] },
                { id: 93, name: word, outputs: [] },
                { id: 94, name: "右", outputs: [] },
              ],
            }),
            step({ id: 3, name: "left" }),
            step({ id: 4, name: "under" }),
            step({ id: 5, name: "right" }),
          ],
          edges: [
            edge({ id: 1, fromId: 1, toId: 2 }),
            edge({ id: 2, fromId: 2, exitName: "左の列へ下りる", toId: 3 }),
            edge({ id: 3, fromId: 2, exitName: word, toId: 4 }),
            edge({ id: 4, fromId: 2, exitName: "右", toId: 5 }),
          ],
        }),
      );
      expect(at(picture, 3).x).toBeLessThan(at(picture, 4).x);
      expect(at(picture, 4).x).toBe(at(picture, 2).x);
      const down = ["edge-2", "edge-3", "edge-4"].map((key) => picture.lines.find((one) => one.key === key)!);
      const [aside, under] = down;
      // The line under its box turns a row lower than the one to the left column, and its name is
      // written in that row, on its left.
      expect(under!.points[1]!.y - aside!.points[1]!.y).toBe(15);
      expect(under!.align).toBe("end");
      expect(under!.at.x).toBeLessThan(Math.min(under!.points[1]!.x, under!.points[2]!.x));
      expect(under!.at.y).toBeLessThan(under!.points[1]!.y);
      expect(under!.at.y).toBeGreaterThan(aside!.points[1]!.y);
      const boxes = down.map((one) => ({ key: one.key, ...wordBox(one) }));
      for (const [nth, a] of boxes.entries()) {
        for (const b of boxes.slice(nth + 1)) {
          expect(overlaps(a, b), `${a.key} / ${b.key}`).toBe(false);
        }
        // No piece of any line runs through a name.
        for (const one of picture.lines) {
          for (const piece of pieces(one)) expect(overlaps(piece, a, true), `${a.key} / ${one.key}`).toBe(false);
        }
      }
    }
  });

  it("stands two boxes of a row further apart where the name of a line down on their right runs past the leg down from the one on the right", () => {
    const word = "もう一度はじめからやり直すもう一度はじめからやり直す";
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          taker(1, "take"),
          step({
            id: 2,
            name: "work",
            exits: [
              { id: 80, name: "完了", outputs: [] },
              { id: 81, name: "*", outputs: [] },
              { id: 82, name: "別", outputs: [] },
            ],
          }),
          step({
            id: 3,
            name: "left",
            exits: [
              { id: 90, name: "完了", outputs: [] },
              { id: 91, name: "*", outputs: [] },
              { id: 92, name: word, outputs: [] },
            ],
          }),
          step({ id: 4, name: "right" }),
          step({ id: 5, name: "one" }),
          step({ id: 6, name: "two" }),
          step({ id: 7, name: "three" }),
        ],
        edges: [
          edge({ id: 1, fromId: 1, toId: 2 }),
          edge({ id: 2, fromId: 2, toId: 3 }),
          edge({ id: 3, fromId: 2, exitName: "別", toId: 4 }),
          edge({ id: 4, fromId: 3, toId: 5 }),
          edge({ id: 5, fromId: 3, exitName: word, toId: 6 }),
          edge({ id: 6, fromId: 4, toId: 7 }),
        ],
      }),
    );
    const long = picture.lines.find((one) => one.key === "edge-5")!;
    // Its leg across is shorter than its name, which is written past its end, on its right, and is
    // longer than a column is across.
    expect(long.align).toBe("start");
    expect(long.at.x).toBeGreaterThan(Math.max(long.points[1]!.x, long.points[2]!.x));
    expect(wordBox(long).right).toBeGreaterThan(at(picture, 7).x);
    // No piece of any line runs through a name.
    for (const one of picture.lines) {
      const words = wordBox(one);
      for (const other of picture.lines) {
        for (const piece of pieces(other)) {
          expect(overlaps(piece, words, true), `${one.key} / ${other.key}`).toBe(false);
        }
      }
    }
  });

  it("stands two boxes further apart where the name of a line down on their left runs over the leg across of a line between them, and on into its name", () => {
    const word = "もう一度はじめからやり直すもう一度はじめからやり直す";
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          taker(1, "take"),
          step({
            id: 2,
            name: "work",
            exits: [
              { id: 80, name: "完了", outputs: [] },
              { id: 81, name: "*", outputs: [] },
              { id: 82, name: "別", outputs: [] },
            ],
          }),
          step({
            id: 3,
            name: "left",
            exits: [
              { id: 90, name: "完了", outputs: [] },
              { id: 91, name: "*", outputs: [] },
              { id: 92, name: word, outputs: [] },
            ],
          }),
          step({ id: 4, name: "right" }),
          step({ id: 5, name: "one" }),
          step({ id: 6, name: "two" }),
          step({ id: 7, name: "three" }),
        ],
        edges: [
          edge({ id: 1, fromId: 1, toId: 2 }),
          edge({ id: 2, fromId: 2, toId: 3 }),
          edge({ id: 3, fromId: 2, exitName: "別", toId: 4 }),
          edge({ id: 4, fromId: 3, toId: 5 }),
          edge({ id: 5, fromId: 3, exitName: word, toId: 6 }),
          edge({ id: 6, fromId: 4, toId: 7 }),
        ],
      }),
    );
    const long = wordBox(picture.lines.find((one) => one.key === "edge-5")!);
    const other = picture.lines.find((one) => one.key === "edge-6")!;
    // The line from the box on the right turns in the same row of words as the long name.
    const across = pieces(other)[1]!;
    expect(across.top).toBe(across.bottom);
    expect(across.top).toBeGreaterThanOrEqual(long.top);
    expect(across.top).toBeLessThan(long.bottom + 15);
    // Its leg across and its name both begin a name's room past the end of the long name.
    expect(across.left - long.right).toBeGreaterThanOrEqual(14);
    expect(wordBox(other).left - long.right).toBeGreaterThanOrEqual(14);
  });

  it("stands a box further out where the name over the turn of a line down from it runs over the leg of a line from the box beside it", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          taker(1, "take"),
          step({
            id: 2,
            name: "work",
            exits: [
              { id: 80, name: "完了", outputs: [] },
              { id: 81, name: "*", outputs: [] },
              { id: 82, name: "別", outputs: [] },
            ],
          }),
          step({
            id: 3,
            name: "left",
            exits: [
              { id: 90, name: "完了", outputs: [] },
              { id: 91, name: "*", outputs: [] },
              { id: 92, name: "差し戻し", outputs: [] },
            ],
          }),
          step({
            id: 4,
            name: "right",
            exits: [
              { id: 95, name: "完了", outputs: [] },
              { id: 96, name: "*", outputs: [] },
              { id: 97, name: "やり直す", outputs: [] },
            ],
          }),
          step({ id: 5, name: "one" }),
          step({ id: 6, name: "two" }),
        ],
        edges: [
          edge({ id: 1, fromId: 1, toId: 2 }),
          edge({ id: 2, fromId: 2, toId: 3 }),
          edge({ id: 3, fromId: 2, exitName: "別", toId: 4 }),
          edge({ id: 4, fromId: 3, toId: 5 }),
          edge({ id: 5, fromId: 3, exitName: "差し戻し", toId: 6 }),
          edge({ id: 6, fromId: 4, toId: 5 }),
          edge({ id: 7, fromId: 4, exitName: "やり直す", toId: 5 }),
        ],
      }),
    );
    const long = picture.lines.find((one) => one.key === "edge-7")!;
    const crossing = picture.lines.find((one) => one.key === "edge-5")!;
    // Its name is written over its own turn, and the line from the box on its left turns higher and
    // crosses it on the way down into the box on the right.
    expect(long.at.x).toBe(long.points[1]!.x - 6);
    expect(crossing.points[1]!.y).toBeLessThan(long.points[1]!.y);
    const words = wordBox(long);
    const leg = pieces(crossing)[2]!;
    expect(leg.top).toBeLessThan(words.top);
    expect(leg.bottom).toBeGreaterThan(words.bottom);
    // That leg comes down a name's room short of where the name starts.
    expect(words.left - leg.left).toBeGreaterThanOrEqual(14);
  });

  it("stands a box further out where the name over the turn of a line down from it runs over the leg of a line from a margin", () => {
    const exits = (id: number, names: string[]) => [
      ...names.map((name, nth) => ({ id: id * 1000 + nth, name, outputs: [] })),
      { id: id * 1000 + 999, name: "*", outputs: [] },
    ];
    const long = ["c2", "やり直す3", "b4", "もう一度やり直す5", "ok6", "a7", "差し戻し8"];
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          taker(1, "take", { exits: exits(1, ["完了", "to3", "to4"]) }),
          step({ id: 2, name: "two" }),
          step({ id: 3, name: "left", exits: exits(3, ["完了", ...long]) }),
          step({ id: 4, name: "right", exits: exits(4, ["完了", "やり直す0", "retry1", "retry2"]) }),
          taker(5, "next"),
          step({ id: 7, name: "work", exits: exits(7, ["完了", "別0"]) }),
          step({ id: 8, name: "check", exits: exits(8, ["完了", "c0"]) }),
        ],
        edges: [
          edge({ id: 2, fromId: 1, exitName: "to3", toId: 3 }),
          edge({ id: 3, fromId: 1, exitName: "to4", toId: 4 }),
          edge({ id: 10, fromId: 3, toId: 5 }),
          ...long.map((exitName, nth) => edge({ id: 13 + nth, fromId: 3, exitName, toId: 5 })),
          edge({ id: 20, fromId: 4, toId: 5 }),
          edge({ id: 21, fromId: 4, exitName: "やり直す0", toId: 5 }),
          edge({ id: 22, fromId: 4, exitName: "retry1", toId: 5 }),
          edge({ id: 23, fromId: 4, exitName: "retry2", toId: 5 }),
          edge({ id: 25, fromId: 5, toId: 7 }),
          edge({ id: 29, fromId: 7, exitName: "別0", toId: 2 }),
          edge({ id: 30, fromId: 7, toId: 8 }),
          edge({ id: 31, fromId: 8, exitName: "c0", toId: 5 }),
        ],
      }),
    );
    const named = picture.lines.find((one) => one.key === "edge-23")!;
    const back = picture.lines.find((one) => one.key === "edge-31")!;
    // Its name is written over its own turn, the lowest of four, over the room before the next
    // stretch; the line back up from the margin comes down into the box below.
    expect(named.at.x).toBe(named.points[1]!.x - 6);
    const leg = pieces(back)[back.points.length - 2]!;
    expect(leg.left).toBe(leg.right);
    expect(leg.bottom).toBe(at(picture, 5).y);
    // That leg does not come down through the name.
    expect(overlaps(wordBox(named), leg, true)).toBe(false);
  });

  it("writes no name over the turn of a line down to the next stretch under a box of the row it leaves", () => {
    const exits = (id: number, names: string[]) => [
      ...names.map((name, nth) => ({ id: id * 1000 + nth, name, outputs: [] })),
      { id: id * 1000 + 999, name: "*", outputs: [] },
    ];
    const long = ["c2", "やり直す3", "b4", "差し戻し5", "ok6", "a7", "差し戻し8"];
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          taker(1, "take", { exits: exits(1, ["完了", "to3", "to4"]) }),
          step({ id: 2, name: "two" }),
          step({ id: 3, name: "left", exits: exits(3, ["完了", ...long]) }),
          step({ id: 4, name: "right", exits: exits(4, ["完了", "やり直す0", "retry1", "retry2"]) }),
          taker(5, "next"),
          step({ id: 7, name: "work", exits: exits(7, ["完了", "別0"]) }),
          step({ id: 8, name: "check", exits: exits(8, ["完了", "c0"]) }),
        ],
        edges: [
          edge({ id: 2, fromId: 1, exitName: "to3", toId: 3 }),
          edge({ id: 3, fromId: 1, exitName: "to4", toId: 4 }),
          edge({ id: 10, fromId: 3, toId: 5 }),
          ...long.map((exitName, nth) => edge({ id: 13 + nth, fromId: 3, exitName, toId: 5 })),
          edge({ id: 20, fromId: 4, toId: 5 }),
          edge({ id: 21, fromId: 4, exitName: "やり直す0", toId: 5 }),
          edge({ id: 22, fromId: 4, exitName: "retry1", toId: 5 }),
          edge({ id: 23, fromId: 4, exitName: "retry2", toId: 5 }),
          edge({ id: 25, fromId: 5, toId: 7 }),
          edge({ id: 29, fromId: 7, exitName: "別0", toId: 2 }),
          edge({ id: 30, fromId: 7, toId: 8 }),
          edge({ id: 31, fromId: 8, exitName: "c0", toId: 5 }),
        ],
      }),
    );
    // Every line from the two boxes down into the box that takes the next task, twelve of them, turns
    // over the room before the next stretch, and its name is written clear of every box.
    const next = at(picture, 5);
    const down = picture.lines.filter((one) => {
      const [start, end] = [one.points[0]!, one.points[one.points.length - 1]!];
      return [3, 4].some((boxId) => start.y === at(picture, boxId).y + at(picture, boxId).h) && end.y === next.y;
    });
    expect(down).toHaveLength(12);
    for (const one of down) {
      for (const box of picture.nodes) {
        const frame = { left: box.x, right: box.x + box.w, top: box.y, bottom: box.y + box.h };
        expect(overlaps(wordBox(one), frame)).toBe(false);
      }
    }
  });

  it("writes the name of a line straight down on its left, and staggers the + of lines side by side in the margin", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          taker(1, "take"),
          step({
            id: 2,
            name: "work",
            exits: [
              { id: 80, name: "完了", outputs: [] },
              { id: 81, name: "*", outputs: [] },
              { id: 82, name: "again", outputs: [] },
            ],
          }),
        ],
        edges: [
          edge({ id: 1, fromId: 1, exitName: "next", toId: 2 }),
          edge({ id: 2, fromId: 2, toId: 1 }),
          edge({ id: 3, fromId: 2, exitName: "again", toId: 1 }),
        ],
      }),
    );
    const down = picture.lines.find((one) => one.key === "edge-1")!;
    expect(down.align).toBe("end");
    expect(down.at.x).toBeLessThan(down.points[0]!.x);
    expect(down.at.x - "next".length * 7).toBeGreaterThanOrEqual(0);
    // The two join into one line into the top box, and each keeps a `+` of its own, a `+` apart.
    const plus = (id: number) => picture.inserts.find((one) => one.edgeId === id)!;
    expect(Math.hypot(plus(2).x - plus(3).x, plus(2).y - plus(3).y)).toBeGreaterThanOrEqual(20);
  });

  it("puts the + on the line: over its leg across, or on its lane in the margin", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [taker(1, "take"), step({ id: 2, name: "work" }), step({ id: 3, name: "check" })],
        edges: [
          edge({ id: 1, fromId: 1, toId: 2 }),
          edge({ id: 2, fromId: 2, toId: 3 }),
          edge({ id: 3, fromId: 3, exitName: "again", toId: 2 }),
        ],
      }),
    );
    const plus = (id: number) => picture.inserts.find((one) => one.edgeId === id)!;
    const across = picture.lines.find((one) => one.key === "edge-1")!;
    expect(plus(1).y).toBe(across.points[1]!.y);
    const lane = picture.lines.find((one) => one.key === "edge-3")!;
    const [, , turn, foot] = lane.points;
    expect(plus(3).x).toBe(turn!.x);
    expect(plus(3).y).toBeGreaterThan(Math.min(turn!.y, foot!.y));
    expect(plus(3).y).toBeLessThan(Math.max(turn!.y, foot!.y));
    // The name is written between the lane and the box, where no lane crosses it, and the picture
    // keeps room for it.
    expect(lane.align).toBe("end");
    expect(lane.at.x - "again".length * 7).toBeGreaterThan(turn!.x);
    expect(turn!.x).toBeGreaterThanOrEqual(0);
  });

  /// A long lane's `+` halfway along it stood beside some other box, apart from its name (`AMB-T-5596`).
  it("puts the + of a line in the margin by its name, at the box it leaves", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          taker(1, "take"),
          step({ id: 2, name: "work" }),
          step({ id: 3, name: "check" }),
          step({ id: 4, name: "review", exits: [{ id: 41, name: "again", outputs: [] }] }),
        ],
        edges: [
          edge({ id: 1, fromId: 1, toId: 2 }),
          edge({ id: 2, fromId: 2, toId: 3 }),
          edge({ id: 3, fromId: 3, toId: 4 }),
          edge({ id: 4, fromId: 4, exitName: "again", toId: 1 }),
        ],
      }),
    );
    const lane = picture.lines.find((one) => one.key === "edge-4")!;
    const plus = picture.inserts.find((one) => one.edgeId === 4)!;
    const [, , turn, foot] = lane.points;
    expect(plus.x).toBe(turn!.x);
    expect(plus.y).toBeLessThan(turn!.y);
    expect(plus.y).toBeGreaterThan(foot!.y);
    expect(Math.abs(plus.y - lane.at.y)).toBeLessThanOrEqual(20);
    // Nearer the box it leaves than the one it goes back to.
    expect(turn!.y - plus.y).toBeLessThan(plus.y - foot!.y);
  });

  it("puts a + on every edge and on no wire", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          taker(1, "take", { exits: [{ id: 91, name: "完了", outputs: [port("note", "value")] }] }),
          step({ id: 2, name: "work", inputs: [port("note", "value")] }),
        ],
        edges: [edge({ id: 1, fromId: 1, toId: 2 }), edge({ id: 2, fromId: 2, ends: "done" })],
        wires: [wire({ id: 1, fromId: 1, fromExitName: "完了", fromPortName: "note", toId: 2, toPortName: "note" })],
      }),
    );
    expect(picture.inserts.map((one) => one.edgeId).sort()).toEqual([1, 2]);
  });

  it("names the required inputs nothing reaches, and says nothing about the ones that are fed", () => {
    const steps = [
      taker(1, "take", { exits: [{ id: 91, name: "完了", outputs: [port("note", "value")] }] }),
      step({
        id: 2,
        name: "Review",
        actionId: 3,
        inputs: [port("note", "value"), port("draft", "file"), port("hint", "value", false)],
      }),
    ];
    const picture = layOut(
      detail({
        entryId: 1,
        placements: steps,
        edges: [edge({ id: 1, fromId: 1, toId: 2 })],
        wires: [wire({ id: 1, fromId: 1, fromExitName: "完了", fromPortName: "note", toId: 2, toPortName: "note" })],
      }),
    );
    expect(at(picture, 2).unfed).toEqual(["draft"]);
    expect(at(picture, 2).name).toBe("Review");
    expect(at(picture, 1).unfed).toEqual([]);
  });

  it("counts no wire from a box's own way out, nor from a box only reached through it, as reaching it", () => {
    // take → work → check → work: "note" into work comes from work itself and from check, which a run
    // only comes to after work — so the first time a run arrives at work, nothing is there.
    const out = (id: number, name: string) => ({ id, name: "完了", outputs: [port(name, "value")] });
    const looped = (wires: ReturnType<typeof wire>[]) =>
      layOut(
        detail({
          entryId: 1,
          placements: [
            taker(1, "take", { exits: [out(91, "seed")] }),
            step({ id: 2, name: "work", inputs: [port("note", "value")], exits: [out(92, "again")] }),
            step({ id: 3, name: "check", exits: [out(93, "back")] }),
          ],
          edges: [
            edge({ id: 1, fromId: 1, toId: 2 }),
            edge({ id: 2, fromId: 2, toId: 3 }),
            edge({ id: 3, fromId: 3, toId: 2 }),
          ],
          wires,
        }),
      );
    const fromSelf = wire({
      id: 1,
      fromId: 2,
      fromExitName: "完了",
      fromPortName: "again",
      toId: 2,
      toPortName: "note",
    });
    const fromAfter = wire({
      id: 2,
      fromId: 3,
      fromExitName: "完了",
      fromPortName: "back",
      toId: 2,
      toPortName: "note",
    });
    const fromBefore = wire({
      id: 3,
      fromId: 1,
      fromExitName: "完了",
      fromPortName: "seed",
      toId: 2,
      toPortName: "note",
    });
    expect(at(looped([fromSelf]), 2).unfed).toEqual(["note"]);
    expect(at(looped([fromSelf, fromAfter]), 2).unfed).toEqual(["note"]);
    expect(at(looped([fromSelf, fromAfter, fromBefore]), 2).unfed).toEqual([]);
  });
});

describe("the entry that files a task", () => {
  /** "File a task" at `at`, with the three inputs the start dialog once handed it and one more. */
  function filing(at: number, entry: number): PicGraph {
    return detail({
      entryId: entry,
      placements: [
        taker(1, "take"),
        taker(2, "タスクを起票する", {
          builtin: "make_task",
          inputs: [
            port("タイトル", "value"),
            port("本文", "value"),
            port("選んだ分類", "value"),
            port("other", "value"),
          ],
        }),
      ].filter((one) => one.id === at || one.id === entry),
      edges: at === entry ? [] : [edge({ id: 1, fromId: entry, toId: at })],
    });
  }

  it("asks for a wire into every input even where the box is what a run starts at", () => {
    // What a launch is handed is filed as a task before the run (`AMB-D-1123`), so nothing reaches
    // the entry's inputs but a wire. Drawn in the screen's words, so only how many is asserted.
    expect(at(layOut(filing(2, 2)), 2).unfed).toHaveLength(4);
    expect(at(layOut(filing(2, 1)), 2).unfed).toHaveLength(4);
  });
});

describe("the picture inside an action", () => {
  /** An action of two steps, the first leaving the action by "done" and the second by the unnamed. */
  function inside(over: Partial<PicGraph> = {}): PicGraph {
    return {
      entryId: 1,
      boxes: [
        step({ id: 1, name: "draft", exits: [{ id: 11, name: "written", outputs: [port("draft", "file")] }] }),
        step({ id: 2, name: "review" }),
      ],
      edges: [
        edge({ id: 21, fromId: 1, exitName: "written", toId: 2 }),
        edge({ id: 22, fromId: 2, ends: "exit" }),
        edge({ id: 23, fromId: 1, exitName: "*", ends: "exit", exitTo: "gave up" }),
      ],
      wires: [],
      boundary: {
        inputs: [port("title", "value")],
        exits: [
          { id: 31, name: "完了", outputs: [] },
          { id: 32, name: "*", outputs: [] },
          { id: 33, name: "gave up", outputs: [port("reason", "file")] },
        ],
      },
      ...over,
    };
  }

  it("marks where a placement comes in over everything, and each way out under everything", () => {
    const picture = layOut(inside());
    const marks = picture.marks.map((one) => `${one.kind}:${one.exitName ?? ""}`);
    // The error way out last, the way the declaration lists them.
    expect(marks).toEqual(["in:", "out:完了", "out:gave up", "out:*"]);
    const lowest = Math.max(...picture.nodes.map((one) => one.y + one.h));
    for (const mark of picture.marks) {
      if (mark.kind === "in") expect(mark.y + mark.h).toBeLessThan(at(picture, 1).y);
      else expect(mark.y).toBeGreaterThan(lowest);
    }
    expect(picture.outFrame).toBeDefined();
  });

  it("draws a line from the top mark into the step opened first", () => {
    const picture = layOut(inside());
    const line = picture.lines.find((one) => one.key === "in")!;
    expect(line.leaves).toBe(true);
    expect(line.points[line.points.length - 1]!.y).toBe(at(picture, 1).y);
  });

  it("ends a line that leaves the action on the mark of the way out it returns to", () => {
    const picture = layOut(inside());
    const gaveUp = picture.marks.find((one) => one.exitName === "gave up")!;
    const line = picture.lines.find((one) => one.key.endsWith("23"))!;
    expect(line.leaves).toBe(true);
    const end = line.points[line.points.length - 1]!;
    expect(end.y).toBe(gaveUp.y);
    expect(end.x).toBeGreaterThanOrEqual(gaveUp.x);
    expect(end.x).toBeLessThanOrEqual(gaveUp.x + gaveUp.w);
  });

  /** Three steps in a row, the last two leaving the action by lines down onto two marks side by side,
   *  the one on the right by a way out whose name is longer than its leg across. */
  function besideMark(): PicGraph {
    const word = "もう一度はじめからやり直すもう一度はじめからやり直す";
    return inside({
      boxes: [
        step({ id: 1, name: "one", exits: [] }),
        step({ id: 2, name: "two", exits: [{ id: 11, name: "*", outputs: [] }] }),
        step({ id: 3, name: "three", exits: [{ id: 12, name: word, outputs: [] }] }),
      ],
      edges: [
        edge({ id: 21, fromId: 2, exitName: "*", ends: "exit", exitTo: "完了" }),
        edge({ id: 22, fromId: 3, exitName: word, ends: "exit", exitTo: "gave up" }),
      ],
    });
  }

  it("lays out a line from the last row down onto a way out whose name, beside the leg into the mark, runs over the leg of another", () => {
    const picture = layOut(besideMark());
    // Laid out with the boxes side by side, its leg across is shorter than its name, which is written
    // beside the leg into the mark and runs over the leg of the line down onto the mark beside it. The
    // two boxes stand further apart for it, the mark being in no row of theirs.
    const long = picture.lines.find((one) => one.key.endsWith("22"))!;
    const gaveUp = picture.marks.find((one) => one.exitName === "gave up")!;
    expect(long.points[long.points.length - 1]!.y).toBe(gaveUp.y);
    // No piece of any line runs through the name of a line between a box and a mark.
    for (const one of picture.lines.filter((line) => line.key !== "in")) {
      const words = wordBox(one);
      for (const other of picture.lines) {
        for (const piece of pieces(other)) {
          expect(overlaps(piece, words, true), `${one.key} / ${other.key}`).toBe(false);
        }
      }
    }
  });

  it("draws the rows as they stand once it has laid them out as many times as it may", () => {
    // Laid out once, the name still runs over the leg: the two boxes are not yet further apart.
    const once = layOut(besideMark(), 1);
    const long = once.lines.find((one) => one.key.endsWith("22"))!;
    const other = once.lines.find((one) => one.key.endsWith("21"))!;
    expect(pieces(other).some((piece) => overlaps(piece, wordBox(long), true))).toBe(true);
    expect(at(once, 3).x).toBeLessThan(at(layOut(besideMark()), 3).x);
  });

  it("draws no line for what the action takes in or hands out (AMB-D-1001)", () => {
    const boxes = [
      step({
        id: 1,
        name: "draft",
        inputs: [port("title", "value")],
        exits: [{ id: 11, name: "*", outputs: [port("reason", "file")] }],
      }),
      step({ id: 2, name: "review" }),
    ];
    const picture = layOut(
      inside({
        boxes,
        wires: [
          wire({ id: 41, fromId: 0, fromPortName: "title", toId: 1, toPortName: "title" }),
          wire({ id: 42, fromId: 1, fromExitName: "*", fromPortName: "reason", toId: 0, toPortName: "reason" }),
        ],
      }),
    );
    // The same picture with no wire at all: the wires change no line, and take no room.
    const without = layOut(inside({ boxes }));
    expect(picture.lines.map((one) => one.key)).toEqual(without.lines.map((one) => one.key));
    expect(picture.width).toBe(without.width);
  });

  it("draws no marks on an automation's picture", () => {
    const picture = layOut(detail({ placements: [step({ id: 1, name: "one" })] }));
    expect(picture.marks).toEqual([]);
    expect(picture.outFrame).toBeUndefined();
  });
});

describe("what the action itself hands in", () => {
  it("counts an input wired from the action itself as fed", () => {
    const picture = layOut({
      entryId: 1,
      boxes: [step({ id: 1, name: "draft", inputs: [port("title", "value")] })],
      edges: [],
      wires: [wire({ id: 41, fromId: 0, fromPortName: "title", toId: 1, toPortName: "title" })],
      boundary: { inputs: [port("title", "value")], exits: [] },
    });
    expect(at(picture, 1).unfed).toEqual([]);
  });
});

describe("a way out nothing has been decided for (AMB-D-1003)", () => {
  it("hangs dashed from its box, with the press beside its name, and the error way out does not", () => {
    const one = detail({
      entryId: 1,
      placements: [step({ id: 1, name: "write" })],
    });
    const picture = layOut(one);
    const box = at(picture, 1);
    const line = picture.lines.find((each) => each.open === true)!;
    expect(picture.lines.filter((each) => each.open === true)).toHaveLength(1);
    expect(line.exitName).toBe("完了");
    expect(line.points[0]).toEqual({ x: line.points[0]!.x, y: box.y + box.h });
    expect(line.points[1]!.y).toBeGreaterThan(box.y + box.h);
    expect(picture.opens).toEqual([expect.objectContaining({ boxId: 1, exitName: "完了" })]);
    // The press stands right of the name, under the line's foot, and inside the picture.
    expect(picture.opens[0]!.x).toBeGreaterThan(line.at.x);
    expect(picture.opens[0]!.y).toBeGreaterThan(line.points[1]!.y);
    expect(picture.width).toBeGreaterThan(picture.opens[0]!.x);
  });

  it("is gone once a line leaves by it, and stands for each of a box's ways out that still says nothing", () => {
    const branching = step({
      id: 1,
      name: "review",
      exits: [
        { id: 51, name: "ok", outputs: [] },
        { id: 52, name: "fix", outputs: [] },
        { id: 53, name: "*", outputs: [] },
      ],
    });
    const decided = layOut(
      detail({
        entryId: 1,
        placements: [branching, step({ id: 2, name: "ship" })],
        edges: [edge({ id: 1, fromId: 1, exitName: "ok", toId: 2 })],
      }),
    );
    expect(decided.opens.map((one) => `${one.boxId}-${one.exitName}`).sort()).toEqual(["1-fix", "2-完了"]);
    const two = layOut(detail({ entryId: 1, placements: [branching] }));
    // Side by side along the box, the one further left hanging lower, so neither press lies over the other.
    const [left, right] = [...two.opens].sort((a, b) => a.x - b.x);
    expect(two.opens).toHaveLength(2);
    expect(left!.y).toBeGreaterThan(right!.y);
  });

  it("stands inside the outline of the task's span, however many hang under the last row", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          taker(1, "take", {
            exits: [
              { id: 61, name: "took", outputs: [port("task", "task_take")] },
              { id: 62, name: "none left", outputs: [] },
              { id: 63, name: "*", outputs: [] },
            ],
          }),
        ],
      }),
    );
    const lap = picture.laps[0]!;
    expect(picture.opens).toHaveLength(2);
    for (const one of picture.opens) {
      expect(one.x).toBeGreaterThan(lap.x);
      expect(one.x + 150).toBeLessThan(lap.x + lap.w);
      expect(one.y + 12).toBeLessThan(lap.y + lap.h);
    }
  });

  it("pushes the row under its box down, so neither the next box nor the line down to it runs through a press", () => {
    const review = (id: number) =>
      step({
        id,
        name: "review",
        exits: [
          { id: 70 + id * 3, name: "ok", outputs: [] },
          { id: 71 + id * 3, name: "fix", outputs: [] },
          { id: 72 + id * 3, name: "*", outputs: [] },
        ],
      });
    const shipped = edge({ id: 9, fromId: 2, ends: "done" });
    // One way out says nothing, and two: the one further left hangs lower, and the row under it with it.
    for (const open of [["fix"], ["fix", "done"]]) {
      const first = review(1);
      first.exits = [...first.exits, ...open.slice(1).map((name) => ({ id: 99, name, outputs: [] }))];
      const picture = layOut(
        detail({
          entryId: 1,
          placements: [first, step({ id: 2, name: "ship" })],
          edges: [edge({ id: 1, fromId: 1, exitName: "ok", toId: 2 }), shipped],
        }),
      );
      const next = at(picture, 2);
      const down = picture.lines.find((one) => one.key === "edge-1")!;
      const turn = down.points[1]!.y;
      expect(picture.opens.filter((one) => one.boxId === 1)).toHaveLength(open.length);
      for (const press of picture.opens.filter((one) => one.boxId === 1)) {
        // Under the press (half of it stands under its middle): the name over the turn, then the next box.
        expect(press.y + 12).toBeLessThan(down.at.y - 12);
        expect(press.y + 12).toBeLessThan(turn);
        expect(press.y + 12).toBeLessThan(next.y);
      }
      // The line down still turns half a row over the box it goes into, as every other does.
      expect(next.y - turn).toBe(28);
    }
  });

  it("stands the next box in its row further right, so a press beside a long name ends short of its lines", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          step({
            id: 1,
            name: "triage",
            exits: [
              { id: 80, name: "ok", outputs: [] },
              { id: 81, name: "fix", outputs: [] },
              { id: 82, name: "*", outputs: [] },
            ],
          }),
          step({
            id: 2,
            name: "pick",
            exits: [
              { id: 83, name: "作るものが無い", outputs: [] },
              { id: 84, name: "*", outputs: [] },
            ],
          }),
          step({ id: 3, name: "ship" }),
        ],
        edges: [
          edge({ id: 1, fromId: 1, exitName: "ok", toId: 2 }),
          edge({ id: 2, fromId: 1, exitName: "fix", toId: 3 }),
          edge({ id: 3, fromId: 3, ends: "done" }),
        ],
      }),
    );
    const [left, right] = [at(picture, 2), at(picture, 3)];
    expect(left.y).toBe(right.y);
    const press = picture.opens.find((one) => one.boxId === 2)!;
    const down = picture.lines.find((one) => one.key === "edge-3")!;
    expect(press.x + wordW(openWord(false)) + 28).toBeLessThan(down.points[0]!.x);
    expect(right.x - (left.x + left.w)).toBeGreaterThan(24);
  });

  it("keeps two boxes side by side 24px apart where no press runs past the one on the left", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          step({
            id: 1,
            name: "triage",
            exits: [
              { id: 80, name: "ok", outputs: [] },
              { id: 81, name: "fix", outputs: [] },
              { id: 82, name: "*", outputs: [] },
            ],
          }),
          step({ id: 2, name: "pick" }),
          step({ id: 3, name: "ship" }),
        ],
        edges: [
          edge({ id: 1, fromId: 1, exitName: "ok", toId: 2 }),
          edge({ id: 2, fromId: 1, exitName: "fix", toId: 3 }),
        ],
      }),
    );
    const [left, right] = [at(picture, 2), at(picture, 3)];
    expect(picture.opens.filter((one) => one.boxId === 2)).toHaveLength(1);
    expect(right.x - (left.x + left.w)).toBe(24);
  });

  it("leaves the room between rows as it was where every way out says something", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [step({ id: 1, name: "write" }), step({ id: 2, name: "ship" })],
        edges: [edge({ id: 1, fromId: 1, toId: 2 }), edge({ id: 2, fromId: 2, ends: "done" })],
      }),
    );
    expect(picture.opens).toEqual([]);
    expect(at(picture, 2).y - (at(picture, 1).y + at(picture, 1).h)).toBe(56);
  });

  it("hangs under the lowest leg its box sends out to the right margin, its name and press across none of them", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          step({ id: 1, name: "take", exits: [{ id: 90, name: "ok", outputs: [] }] }),
          step({ id: 2, name: "work", exits: [] }),
          step({
            id: 3,
            name: "check",
            exits: [
              { id: 91, name: "again", outputs: [] },
              { id: 92, name: "redo", outputs: [] },
              { id: 93, name: "none left", outputs: [] },
              { id: 94, name: "*", outputs: [] },
            ],
          }),
        ],
        edges: [
          edge({ id: 1, fromId: 1, exitName: "ok", toId: 2 }),
          edge({ id: 2, fromId: 3, exitName: "again", toId: 3 }),
          edge({ id: 3, fromId: 3, exitName: "redo", toId: 3 }),
        ],
      }),
    );
    const box = at(picture, 3);
    const open = picture.lines.find((one) => one.key === "open-3-none left")!;
    const press = picture.opens.find((one) => one.boxId === 3)!;
    const legs = picture.lines.filter((one) => one.key === "edge-2" || one.key === "edge-3");
    // Both leave for the right margin, one turning a row lower than the other.
    for (const leg of legs) expect(leg.points[2]!.x).toBeGreaterThan(box.x + box.w);
    expect(new Set(legs.map((leg) => leg.points[1]!.y)).size).toBe(2);
    const pressBox = {
      left: press.x,
      right: press.x + wordW(openWord(false)) + 28,
      top: press.y - 12,
      bottom: press.y + 12,
    };
    for (const piece of legs.flatMap(pieces)) {
      expect(overlaps(wordBox(open), piece, true)).toBe(false);
      expect(overlaps(pressBox, piece, true)).toBe(false);
    }
    // The name and the press still stand under the foot of their own line.
    expect(open.at.y).toBeGreaterThan(open.points[1]!.y);
    expect(press.y).toBeGreaterThan(open.points[1]!.y);
  });

  it("hangs the name of a line that goes nowhere under the lowest leg its box sends out to the right margin", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          step({ id: 1, name: "take", exits: [{ id: 90, name: "ok", outputs: [] }] }),
          step({ id: 2, name: "work", exits: [] }),
          step({
            id: 3,
            name: "check",
            exits: [
              { id: 91, name: "again", outputs: [] },
              { id: 92, name: "redo", outputs: [] },
              { id: 93, name: "none left", outputs: [] },
              { id: 94, name: "*", outputs: [] },
            ],
          }),
        ],
        edges: [
          edge({ id: 1, fromId: 1, exitName: "ok", toId: 2 }),
          edge({ id: 2, fromId: 3, exitName: "again", toId: 3 }),
          edge({ id: 3, fromId: 3, exitName: "redo", toId: 3 }),
          edge({ id: 4, fromId: 3, exitName: "none left", ends: "done" }),
        ],
      }),
    );
    const box = at(picture, 3);
    expect(picture.opens.filter((one) => one.boxId === 3)).toEqual([]);
    const done = picture.lines.find((one) => one.key === "edge-4")!;
    const legs = picture.lines.filter((one) => one.key === "edge-2" || one.key === "edge-3");
    for (const leg of legs) expect(leg.points[2]!.x).toBeGreaterThan(box.x + box.w);
    for (const piece of legs.flatMap(pieces)) expect(overlaps(wordBox(done), piece, true)).toBe(false);
    // The name still stands under the foot of its own line.
    expect(done.at.y).toBeGreaterThan(done.points[1]!.y);
  });

  it("hangs under the lowest leg another box of its row sends out under it to a margin, its name and press across none of them", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [
          step({
            id: 1,
            name: "take",
            exits: [
              { id: 90, name: "ok", outputs: [] },
              { id: 91, name: "more", outputs: [] },
            ],
          }),
          step({
            id: 2,
            name: "check",
            exits: [
              { id: 92, name: "ok", outputs: [] },
              { id: 93, name: "none left", outputs: [] },
              { id: 94, name: "*", outputs: [] },
            ],
          }),
          step({
            id: 3,
            name: "work",
            exits: [
              { id: 95, name: "ok", outputs: [] },
              { id: 96, name: "again", outputs: [] },
              { id: 97, name: "redo", outputs: [] },
              { id: 98, name: "*", outputs: [] },
            ],
          }),
          step({ id: 4, name: "sort" }),
          step({ id: 5, name: "file" }),
          step({ id: 6, name: "send" }),
          step({ id: 7, name: "keep" }),
        ],
        edges: [
          edge({ id: 1, fromId: 1, exitName: "ok", toId: 2 }),
          edge({ id: 2, fromId: 1, exitName: "more", toId: 3 }),
          edge({ id: 3, fromId: 2, exitName: "ok", toId: 4 }),
          edge({ id: 4, fromId: 3, exitName: "ok", toId: 5 }),
          edge({ id: 5, fromId: 4, toId: 6 }),
          edge({ id: 6, fromId: 5, toId: 7 }),
          edge({ id: 7, fromId: 3, exitName: "again", toId: 6 }),
          edge({ id: 8, fromId: 3, exitName: "redo", toId: 6 }),
        ],
      }),
    );
    const [check, work] = [at(picture, 2), at(picture, 3)];
    const open = picture.lines.find((one) => one.key === "open-2-none left")!;
    const press = picture.opens.find((one) => one.boxId === 2)!;
    const legs = picture.lines.filter((one) => one.key === "edge-7" || one.key === "edge-8");
    // The two boxes share a row, and the legs of the right one run under the left one to the left margin.
    expect(check.y).toBe(work.y);
    expect(check.x).toBeLessThan(work.x);
    for (const leg of legs) expect(leg.points[2]!.x).toBeLessThan(check.x);
    const pressBox = {
      left: press.x,
      right: press.x + wordW(openWord(false)) + 28,
      top: press.y - 12,
      bottom: press.y + 12,
    };
    for (const piece of legs.flatMap(pieces)) {
      expect(overlaps(wordBox(open), piece, true)).toBe(false);
      expect(overlaps(pressBox, piece, true)).toBe(false);
    }
    // The name and the press still stand under the foot of their own line.
    expect(open.at.y).toBeGreaterThan(open.points[1]!.y);
    expect(press.y).toBeGreaterThan(open.points[1]!.y);
  });

  it("is not drawn for the way out a built-in never leaves by", () => {
    const picture = layOut(
      detail({
        entryId: 1,
        placements: [step({ id: 1, name: "file", neverLeavesBy: "完了" })],
      }),
    );
    expect(picture.opens).toEqual([]);
  });
});

describe("one role's round, as the build screen draws it", () => {
  const byRole: AutomationCarrierDto = {
    agent: "claude-code",
    model: "opus",
    chosenAt: { kind: "role", roleId: 20 },
    agentByStep: false,
    modelByStep: false,
  };
  // Research hands Design its task; Design writes, checks, goes back to writing on "again", and hands
  // Build the rest. What Design writes takes the notes Research wrote, by a wire from its box.
  const roles: AutomationDetailDto["roles"] = [
    { id: 10, name: "Research", headcount: 1, startsBy: "task", entryPlacementId: 1, passes: [] },
    { id: 20, name: "Design", headcount: 1, startsBy: "task", entryPlacementId: 2, passes: [] },
    { id: 30, name: "Build", headcount: 1, startsBy: "task", entryPlacementId: 5, passes: [] },
    { id: 40, name: "Upkeep", headcount: 1, startsBy: "task", passes: [] },
  ];
  const automation: AutomationDetailDto = {
    id: 7,
    projectId: 1,
    name: "Morning round",
    notes: "",
    archived: false,
    triggers: [],
    roles,
    placements: [
      step({
        id: 1,
        name: "調べる",
        roleId: 10,
        exits: [
          { id: 101, name: "完了", outputs: [port("notes", "value")] },
          { id: 102, name: "*", outputs: [] },
        ],
      }),
      step({ id: 2, name: "設計", roleId: 20 }),
      step({
        id: 3,
        name: "書く",
        roleId: 20,
        inputs: [port("notes", "value")],
        steps: [
          { stepId: 1, name: "案を考える", interactive: false, script: false, builtin: false, cleanRoom: false, carrier: byRole },
          { stepId: 2, name: "設計を書く", interactive: false, script: false, builtin: false, cleanRoom: false, carrier: byRole },
        ],
      }),
      step({
        id: 4,
        name: "確かめる",
        roleId: 20,
        exits: [
          { id: 401, name: "完了", outputs: [] },
          { id: 402, name: "again", outputs: [] },
          { id: 403, name: "*", outputs: [] },
        ],
      }),
      step({ id: 5, name: "実装", roleId: 30 }),
    ],
    edges: [
      edge({ id: 1, fromId: 1, toId: 2 }),
      edge({ id: 2, fromId: 2, toId: 3 }),
      edge({ id: 3, fromId: 3, toId: 4 }),
      edge({ id: 4, fromId: 4, exitName: "again", toId: 3 }),
      edge({ id: 5, fromId: 4, toId: 5 }),
    ],
    wires: [wire({ id: 1, fromId: 1, fromExitName: "完了", fromPortName: "notes", toId: 3, toPortName: "notes" })],
    maxHeadcount: 10,
    maxRunLimit: 100,
    prioritized: false,
    failureValues: [],
    heldBy: [],
    unsaved: false,
    unsavedRoles: [],
    unsavedWhole: false,
    saveBlocks: [],
  };

  it("draws only the boxes the role's round reaches, from where the round starts", () => {
    const graph = automationGraph(automation, 20)!;
    expect(graph.boxes.map((box) => box.id)).toEqual([2, 3, 4]);
    expect(graph.entryId).toBe(2);
    expect(graph.edges.map((one) => one.id)).toEqual([2, 3, 4, 5]);
  });

  it("draws a box no round reaches on every role's picture, its lines in the picture rather than received or handed on", () => {
    // A line moved off the tidying box leaves it on no round: it still goes on into Design and Build.
    const stray: AutomationDetailDto = {
      ...automation,
      placements: [...automation.placements, step({ id: 6, name: "片付ける" })],
      edges: [
        ...automation.edges,
        edge({ id: 6, fromId: 6, toId: 3 }),
        edge({ id: 7, fromId: 6, exitName: "*", toId: 5 }),
      ],
    };
    for (const roleId of [10, 20, 30, 40]) {
      expect(automationGraph(stray, roleId)!.boxes.map((box) => box.id)).toContain(6);
      expect(automationGraph(stray, roleId)!.edges.map((one) => one.id)).toEqual(expect.arrayContaining([6, 7]));
    }
    const design = automationGraph(stray, 20)!;
    expect(design.boxes.map((box) => box.id)).toEqual([2, 3, 4, 6]);
    // The line into Design's round is drawn, so the action is not among where the round receives from.
    expect(design.round!.receives.roles).toEqual(["Research"]);
    expect(design.round!.handOff.has(6)).toBe(false);
    // Its line out to Build's box is named for Build, but Design hands Build only what its own round does.
    expect(design.round!.handOff.get(7)).toBe("Build");
    expect(design.round!.passes.map((one) => one.role.name)).toEqual(["Build"]);
    // Research hands Design its task by its own line, and nothing on to Build through the box on no round.
    expect(automationGraph(stray, 10)!.round!.passes.map((one) => one.role.name)).toEqual(["Design"]);
    // It stands on the picture, where it can be picked, though the round does not reach it.
    expect(layOut(design).nodes.map((node) => node.boxId)).toContain(6);
  });

  it("says where the round receives its task from, and whom it hands on to", () => {
    expect(automationGraph(automation, 20)!.round).toMatchObject({
      role: { id: 20, name: "Design" },
      receives: { failures: false, triggers: [], filed: [], roles: ["Research"] },
      passes: [{ role: { id: 30, name: "Build" }, depends: false }],
    });
    expect(automationGraph(automation, 20)!.round!.roles).toBe(automation.roles);
    // A line out to another role's box files no task, so it names none.
    expect(automationGraph(automation, 20)!.round!.passes[0]!.task).toBeUndefined();
    // Nothing but a person hands Research its task, and no role comes after the last.
    expect(automationGraph(automation, 10)!.round).toMatchObject({
      receives: { failures: false, triggers: [], filed: [], roles: [] },
    });
    expect(automationGraph(automation, 30)!.round).toMatchObject({ passes: [] });
  });

  it("hands on each task the round files for another role, by its title or the action that files it", () => {
    const filing: AutomationDetailDto = {
      ...automation,
      roles: automation.roles.map((one) =>
        one.id === 20
          ? {
              ...one,
              passes: [
                { toRole: 40, placement: 4, name: "Report", depends: false },
                { toRole: 30, placement: 4, name: "File the build", depends: true, taskRef: "T-9", taskTitle: "Add the tests" },
                { toRole: 99, placement: 4, name: "To a role that is gone", depends: false },
              ],
            }
          : one,
      ),
    };
    // The tasks it files first, in their order; the line out to Build adds nothing, as a task already
    // names Build; a role that is gone is left out.
    const passes = automationGraph(filing, 20)!.round!.passes;
    expect(passes.map((one) => [one.role.name, one.task, one.depends])).toEqual([
      ["Upkeep", "Report", false],
      ["Build", "Add the tests", true],
    ]);
    // The role filed for receives each task by the role that files it, by its title or the action.
    const filed = (roleId: number) =>
      automationGraph(filing, roleId)!.round!.receives.filed.map((one) => [one.role.name, one.task, one.depends]);
    expect(filed(30)).toEqual([["Design", "Add the tests", true]]);
    expect(filed(40)).toEqual([["Design", "Report", false]]);
    expect(filed(20)).toEqual([]);
  });

  it("says the round receives a failed round's incident and the tasks its triggers file", () => {
    const trigger = (id: number, name: string, roleId: number | undefined, enabled = true): AutomationTriggerDto => ({
      id,
      enabled,
      name,
      roleId,
      when: { kind: "every", minutes: 60 },
      task: { kind: "fixed", title: name, notes: "" },
      values: [],
      nextAt: "2026-11-07T00:00:00Z",
    });
    const upkept: AutomationDetailDto = {
      ...automation,
      failuresTo: { kind: "role", roleId: 40 },
      triggers: [
        trigger(1, "Daily check", 40),
        trigger(2, "Top up", 20),
        trigger(3, "Switched off", 40, false),
        trigger(4, "Nightly sweep", 40),
        trigger(5, "On no role", undefined),
      ],
    };
    // Only the triggers switched on that file this role's task, in the order they are written.
    const names = (roleId: number) => automationGraph(upkept, roleId)!.round!.receives.triggers.map((one) => one.name);
    expect(automationGraph(upkept, 40)!.round).toMatchObject({ receives: { failures: true, roles: [] } });
    expect(names(40)).toEqual(["Daily check", "Nightly sweep"]);
    expect(automationGraph(upkept, 20)!.round).toMatchObject({ receives: { failures: false, roles: ["Research"] } });
    expect(names(20)).toEqual(["Top up"]);
    // Failures filed to a person are no role's to receive.
    expect(automationGraph({ ...upkept, failuresTo: { kind: "human" } }, 40)!.round).toMatchObject({
      receives: { failures: false },
    });
  });

  it("draws the whole automation where no role is given, or the role is gone", () => {
    expect(automationGraph(automation)!.boxes).toHaveLength(5);
    expect(automationGraph(automation)!.round).toBeUndefined();
    expect(automationGraph(automation, 99)!.boxes).toHaveLength(5);
  });

  it("lays the actions out from left to right, each line out of a box's right edge into the next one's left", () => {
    const picture = layOut(automationGraph(automation, 20));
    const [write, check, design] = [at(picture, 3), at(picture, 4), at(picture, 2)];
    expect(design.x + design.w).toBeLessThan(write.x);
    expect(write.x + write.w).toBeLessThan(check.x);
    expect(new Set([design.y, write.y, check.y]).size).toBe(1);
    const line = picture.lines.find((one) => one.key === "edge-2")!;
    expect(line.points[0]!.x).toBe(design.x + design.w);
    expect(line.points[line.points.length - 1]).toEqual({ x: write.x, y: write.y + write.h / 2 });
    // Its `+` is on the leg into the next box, between the two.
    const plus = picture.inserts.find((one) => one.edgeId === 2)!;
    expect(plus.x).toBeGreaterThan(design.x + design.w);
    expect(plus.x).toBeLessThan(write.x);
    // The whole automation's picture is still laid out down.
    const whole = layOut(automationGraph(automation));
    expect(at(whole, 3).y).toBeGreaterThan(at(whole, 2).y);
  });

  it("sizes each action's box to what it says, so the actions of a round are seen side by side", () => {
    const picture = layOut(automationGraph(automation, 20));
    for (const node of picture.nodes) {
      // As wide as its name or its row of steps, between the least and the most an action's box takes.
      expect(node.w).toBeLessThanOrEqual(440);
      expect(node.w).toBeGreaterThanOrEqual(132);
      // As tall as its lines: the name, and the steps under it at the least — one row of cards here.
      expect(node.h).toBeLessThan(140);
      expect(node.h % 2).toBe(0);
    }
  });

  it("makes room in an action's box for the marks after its name, so the name is not cut", () => {
    // One action alone on its role's round, its name long enough that the box is wider than the least.
    const widthOf = (over: Partial<AutomationPlacementDto>, forYou?: ReadonlySet<number>) => {
      const alone: AutomationDetailDto = {
        ...automation,
        roles: [{ id: 20, name: "Design", headcount: 1, startsBy: "task", entryPlacementId: 1, passes: [] }],
        placements: [
          step({
            id: 1,
            name: "Write the design notes",
            roleId: 20,
            steps: [{ stepId: 1, name: "a", interactive: false, script: false, builtin: false, cleanRoom: false, carrier: byRole }],
            ...over,
          }),
        ],
        edges: [],
        wires: [],
      };
      return at(layOut(automationGraph(alone, 20, undefined, forYou)), 1).w;
    };
    const plain = widthOf({});
    expect(plain).toBeGreaterThan(132);
    // Each mark takes its words and the head's gap before them.
    expect(widthOf({ steps: [] }) - plain).toBe(4 + wordW(t("auto.pic.emptyMark")));
    expect(widthOf({ draft: true }) - plain).toBe(4 + wordW(t("chip.draft")));
    expect(widthOf({ version: 1, latestVersion: 2 }) - plain).toBe(4 + wordW(tf("auto.pic.behindMark", { version: 1 })));
    // The mark that says Amenbo put the box on for the reader takes its padding besides.
    expect(widthOf({}, new Set([1])) - plain).toBe(4 + 8 + wordW(t("auto.pic.placedForYou")));
    // The warning takes its icon and the count of what the box is missing. A role's round does not
    // warn yet, so it is measured on its own.
    expect(marksW({ empty: false, draft: false, behind: undefined, unfed: ["notes", "plan"] })).toBe(4 + 18 + wordW("2"));
    // Two marks take the room of both.
    expect(widthOf({ steps: [], version: 1, latestVersion: 2 }) - plain).toBe(
      8 + wordW(t("auto.pic.emptyMark")) + wordW(tf("auto.pic.behindMark", { version: 1 })),
    );
  });

  it("stands the boxes the round branches to one under another in the same column", () => {
    const branched: AutomationDetailDto = {
      ...automation,
      placements: [
        ...automation.placements.filter((one) => one.id !== 2),
        step({
          id: 2,
          name: "設計",
          roleId: 20,
          exits: [
            { id: 201, name: "完了", outputs: [] },
            { id: 202, name: "short", outputs: [] },
            { id: 203, name: "*", outputs: [] },
          ],
        }),
      ],
      edges: [...automation.edges, edge({ id: 6, fromId: 2, exitName: "short", toId: 4 })],
    };
    const picture = layOut(automationGraph(branched, 20));
    const [design, write, check] = [at(picture, 2), at(picture, 3), at(picture, 4)];
    // The checking box is reached past the writing one, so it stands a column further on, and the line
    // to it runs under them.
    expect(check.x).toBeGreaterThan(write.x);
    const skip = picture.lines.find((one) => one.key === "edge-6")!;
    expect(skip.points[0]!.y).toBe(design.y + design.h);
    expect(skip.points[1]!.y).toBeGreaterThan(Math.max(write.y + write.h, check.y + check.h));
    expect(skip.points[skip.points.length - 1]!.y).toBe(check.y + check.h);
    expect(picture.inserts.some((one) => one.edgeId === 6)).toBe(true);
    // It lands left of the line the checking box hands on by, and runs through none of its name.
    const out = picture.lines.find((one) => one.key === "edge-5")!;
    const landX = skip.points[skip.points.length - 1]!.x;
    expect(landX).toBeLessThan(out.points[0]!.x);
    for (const piece of pieces(skip)) expect(overlaps(piece, wordBox(out), true)).toBe(false);
  });

  it("hangs the line out of the round as one that goes nowhere, naming the role it hands on to", () => {
    const picture = layOut(automationGraph(automation, 20));
    const out = picture.lines.find((line) => line.key === "edge-5")!;
    expect(out.points).toHaveLength(2);
    expect(out.handsTo).toBe("Build");
    expect(edgeWord(out)).toContain(tf("auto.pic.endsHandsTo", { to: "Build" }));
    // It is still an edge, and a box can be put in on it.
    expect(picture.inserts.some((one) => one.edgeId === 5)).toBe(true);
  });

  it("draws the line going back as a loop under the box it goes back to, not as a line", () => {
    const picture = layOut(automationGraph(automation, 20));
    expect(picture.lines.some((line) => line.key === "edge-4")).toBe(false);
    expect(at(picture, 3).returns).toEqual([{ no: 4, exitName: "again", builtin: undefined }]);
    expect(at(picture, 4).returns).toBeUndefined();
    // Its way out is decided, so no press for the next action hangs from it.
    expect(picture.opens.some((one) => one.boxId === 4 && one.exitName === "again")).toBe(false);
    // The whole automation's picture still draws it as a line.
    expect(layOut(automationGraph(automation)).lines.find((line) => line.key === "edge-4")?.back).toBe(true);
  });

  it("numbers each box as the whole automation does, and holds the steps inside each action", () => {
    const picture = layOut(automationGraph(automation, 20));
    expect(picture.nodes.map((node) => node.no)).toEqual([2, 3, 4]);
    expect(at(picture, 3).steps).toMatchObject([
      { name: "案を考える", kind: "role" },
      { name: "設計を書く", kind: "role" },
    ]);
    expect(at(picture, 2).steps).toEqual([]);
  });

  it("goes on to the next row where the steps do not fit in one, and stands taller for it", () => {
    const many = (count: number): AutomationDetailDto => ({
      ...automation,
      placements: automation.placements.map((one) =>
        one.id === 3
          ? {
              ...one,
              steps: Array.from({ length: count }, (_, n) => ({
                stepId: n + 1,
                name: `手順を一つ進める ${n + 1}`,
                interactive: false,
                script: false,
                builtin: false,
                cleanRoom: false,
                carrier: byRole,
              })),
            }
          : one,
      ),
    });
    const one = at(layOut(automationGraph(many(1), 20)), 3);
    const five = at(layOut(automationGraph(many(5), 20)), 3);
    // Wider for the steps on one row, up to the widest a box gets, and taller by the rows past it.
    expect(five.w).toBeGreaterThan(one.w);
    expect(five.w).toBeLessThanOrEqual(440);
    expect(five.h).toBeGreaterThan(one.h);
    expect(five.h % 2).toBe(0);
  });

  it("stands no taller for steps that fit on one row, and draws each card as wide as it measured it", () => {
    const withSteps = (steps: AutomationPlacementStepDto[]): AutomationDetailDto => ({
      ...automation,
      placements: automation.placements.map((one) => (one.id === 3 ? { ...one, steps } : one)),
    });
    const step = (stepId: number, name: string, over: Partial<AutomationPlacementStepDto> = {}) => ({
      stepId,
      name,
      interactive: false,
      script: false,
      builtin: false,
      cleanRoom: false,
      carrier: byRole,
      ...over,
    });
    const one = at(layOut(automationGraph(withSteps([step(1, "実装する")]), 20)), 3);
    // Words short enough that every kind stays on one line of its card in the language the tests run in.
    const three = at(
      layOut(
        automationGraph(
          withSteps([
            step(1, "実装する"),
            step(2, "差分を読む", { carrier: { ...byRole, chosenAt: { kind: "step" }, agent: "cx", agentByStep: true } }),
            step(3, "テスト", { script: true }),
          ]),
          20,
        ),
      ),
      3,
    );
    expect(three.h).toBe(one.h);
    const widths = three.steps!.map((card) => card.w);
    expect(widths.every((w) => w <= 170)).toBe(true);
    // The cards and the two arrows between them, with the gaps, fit inside the box on one row.
    expect(widths.reduce((sum, w) => sum + w, 0) + 2 * (14 + 2 * 6)).toBeLessThanOrEqual(three.w - 18);

    // Each card makes room for the badge before its name, and a clean room's lock makes more — here,
    // a name wider than the kind under it.
    const cardW = (over: Partial<AutomationPlacementStepDto>) =>
      at(layOut(automationGraph(withSteps([step(1, "画面で動きを確かめる", over)]), 20)), 3).steps![0].w;
    const plain = cardW({});
    expect(plain).toBeGreaterThan(wordW("画面で動きを確かめる") + 18 + 5);
    expect(cardW({ cleanRoom: true })).toBeGreaterThan(plain);
    // A row of cards with no kind under the name — scripts only — stands lower.
    const scripts = at(layOut(automationGraph(withSteps([step(1, "テスト", { script: true })]), 20)), 3);
    expect(scripts.h).toBeLessThan(one.h);
    expect(scripts.h % 2).toBe(0);
  });

  it("lets a kind too long for its card go on to the next line, and stands taller for it", () => {
    const withAgent = (agent: string): AutomationDetailDto => ({
      ...automation,
      placements: automation.placements.map((one) =>
        one.id === 3
          ? {
              ...one,
              steps: [
                {
                  stepId: 1,
                  name: "画面で動きを確かめる",
                  interactive: false,
                  script: false,
                  builtin: false,
                  cleanRoom: false,
                  carrier: { ...byRole, chosenAt: { kind: "step" }, agent, agentByStep: true },
                },
              ],
            }
          : one,
      ),
    });
    const short = at(layOut(automationGraph(withAgent("cx"), 20)), 3);
    const long = at(layOut(automationGraph(withAgent("cx"), 20, () => "とても長い名前のエージェント")), 3);
    expect(long.steps![0].ownAgent).toBe("とても長い名前のエージェント");
    expect(long.steps![0].w).toBe(170);
    expect(long.h).toBeGreaterThan(short.h);
    expect(long.h % 2).toBe(0);
  });

  it("counts an input fed from another role's box as reached", () => {
    expect(at(layOut(automationGraph(automation, 20)), 3).unfed).toEqual([]);
    expect(at(layOut(automationGraph(automation)), 3).unfed).toEqual([]);
  });

  it("warns of a required input nothing reaches, reading from where each role's round starts", () => {
    // The whole picture has no entry of its own: each role's round starts at its own box.
    const unwired: AutomationDetailDto = { ...automation, wires: [] };
    const whole = automationGraph(unwired)!;
    expect(whole.entryId).toBeUndefined();
    expect(whole.starts).toEqual([1, 2, 5]);
    expect(at(layOut(whole), 3).unfed).toEqual(["notes"]);
    expect(at(layOut(automationGraph(unwired, 20)), 3).unfed).toEqual(["notes"]);
  });

  it("does not warn on a box no round's start reaches", () => {
    const stray: AutomationDetailDto = {
      ...automation,
      placements: [...automation.placements, step({ id: 6, name: "片付ける", roleId: 40, inputs: [port("notes", "value")] })],
    };
    expect(at(layOut(automationGraph(stray)), 6).unfed).toEqual([]);
  });

  it("numbers the whole picture's boxes in the order they are listed, as before the walk read the starts", () => {
    const numberOf = pictureOrder(automationGraph(automation)!).numberOf;
    expect([...numberOf]).toEqual([
      [1, 1],
      [2, 2],
      [3, 3],
      [4, 4],
      [5, 5],
    ]);
  });

  it("has nothing to draw for a role whose round reaches nothing", () => {
    expect(layOut(automationGraph(automation, 40)).nodes).toEqual([]);
  });
});

describe("the kind of a step inside an action", () => {
  const base: AutomationPlacementStepDto = { stepId: 1, name: "差分を読む", interactive: false, script: false, builtin: false, cleanRoom: false };
  const carrier = (over: Partial<AutomationCarrierDto>): AutomationCarrierDto => ({
    agent: "claude-code",
    model: "opus",
    chosenAt: { kind: "role", roleId: 1 },
    agentByStep: false,
    modelByStep: false,
    ...over,
  });

  it("asks a script first, then a person, then what the step chose, then the default it falls back to", () => {
    const own = carrier({ chosenAt: { kind: "step" }, modelByStep: true, model: "haiku" });
    expect(stepKind({ ...base, script: true, interactive: true }).kind).toBe("script");
    expect(stepKind({ ...base, builtin: true }).kind).toBe("builtin");
    expect(stepKind({ ...base, interactive: true, carrier: own }).kind).toBe("ask");
    expect(stepKind({ ...base, carrier: own })).toEqual({ name: "差分を読む", kind: "own", ownModel: "haiku" });
    expect(stepKind({ ...base, carrier: carrier({}) }).kind).toBe("role");
    expect(stepKind({ ...base, carrier: carrier({ chosenAt: { kind: "amenbo" } }) }).kind).toBe("amenbo");
    expect(stepKind(base).kind).toBe("unset");
  });

  it("badges a script, a built-in, and every other step as an AI's, with the lock of a clean room on an AI's alone", () => {
    expect(picStepBy(stepKind({ ...base, script: true }))).toBe("script");
    expect(picStepBy(stepKind({ ...base, builtin: true }))).toBe("builtin");
    // A step that asks a person is an AI's step.
    expect(picStepBy(stepKind({ ...base, interactive: true }))).toBe("ai");
    expect(picStepBy(stepKind(base))).toBe("ai");
    expect(stepKind({ ...base, cleanRoom: true })).toEqual({ name: "差分を読む", cleanRoom: true, kind: "unset" });
    expect(stepKind({ ...base, interactive: true, cleanRoom: true }).cleanRoom).toBe(true);
    expect(stepKind(base).cleanRoom).toBeUndefined();
  });

  it("says what a step chose for itself, and only what it set apart", () => {
    const agentOnly = stepKind(
      { ...base, carrier: carrier({ chosenAt: { kind: "step" }, agent: "browser", agentByStep: true }) },
      (id) => (id === "browser" ? "ブラウザ操作" : id),
    );
    expect(stepKindWord(agentOnly)).toBe(
      tf("auto.pic.stepOwn", { what: tf("auto.pic.stepOwnAgent", { name: "ブラウザ操作" }) }),
    );
    const modelOnly = stepKind({ ...base, carrier: carrier({ chosenAt: { kind: "step" }, model: "haiku", modelByStep: true }) });
    expect(stepKindWord(modelOnly)).toBe(tf("auto.pic.stepOwn", { what: tf("auto.pic.stepOwnModel", { name: "haiku" }) }));
    // A model of its own that is the agent's own default.
    const noModel = stepKind({ ...base, carrier: carrier({ chosenAt: { kind: "step" }, model: undefined, modelByStep: true }) });
    expect(stepKindWord(noModel)).toBe(
      tf("auto.pic.stepOwn", { what: tf("auto.pic.stepOwnModel", { name: t("auto.step.modelDefault") }) }),
    );
    const both = stepKindWord(
      stepKind({ ...base, carrier: carrier({ chosenAt: { kind: "step" }, agentByStep: true, modelByStep: true }) }),
    );
    expect(both).toContain(tf("auto.pic.stepOwnAgent", { name: "claude-code" }));
    expect(both).toContain(tf("auto.pic.stepOwnModel", { name: "opus" }));
    // A script's and a built-in's badge says all there is: no second line.
    expect(stepKindWord(stepKind({ ...base, script: true }))).toBeNull();
    expect(stepKindWord(stepKind({ ...base, builtin: true }))).toBeNull();
    expect(stepKindWord(stepKind(base))).toBe(t("auto.pic.stepUnset"));
  });
});
