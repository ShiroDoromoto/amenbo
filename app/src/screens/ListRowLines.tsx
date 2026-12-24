import type { CSSProperties } from "react";
import type { TaskCard } from "../mock/types";
import { listStep, type LaneLink, type RowLines } from "./listChains";

/** From the middle of one lane to the middle of the next, in CSS pixels. */
const LANE_STEP = 20;
/** The side of a dot, and so the width of a margin with one lane. `.lanes` in components.css draws it. */
const DOT = 12;
/** The margin has room for this many lanes even where fewer are used, so most pages have the same margin. */
const MIN_LANES = 2;

const laneX = (lane: number) => DOT / 2 + lane * LANE_STEP;

/** The width of the margin that holds every line and dot of a page, the same on each of its rows. */
export function linesWidth(rows: RowLines[]): number {
  const last = Math.max(
    MIN_LANES - 1,
    ...rows.flatMap((row) => [row.dot, ...[...row.up, ...row.down].map((link) => link.to)]),
  );
  return laneX(last) + DOT / 2;
}

// A row shows the half of each line that lies in it, on a box 100 high whatever the row's height. A line that
// changes lane is one curve from the middle of a row to the middle of the next. Both rows draw all of it and
// `.lanes__lines` in components.css cuts it: a curve that ended where the rows meet would end square to its own
// slope, and the two halves would show a step there. A straight line runs on past the row to the same cut.
// Every half also goes a little past the middle, so that no gap shows where the two of a passing line meet.
const curve = (a: number, b: number, top: number) =>
  `M${a} ${top - 1}L${a} ${top}C${a} ${top + 50} ${b} ${top + 50} ${b} ${top + 100}L${b} ${top + 101}`;
function upPath({ from, to }: LaneLink): string {
  const [a, b] = [laneX(from), laneX(to)];
  return a === b ? `M${b} -50V51` : curve(a, b, -50);
}
function downPath({ from, to }: LaneLink): string {
  const [a, b] = [laneX(from), laneX(to)];
  return a === b ? `M${a} 49V150` : curve(a, b, 50);
}

/**
 * The margin of one row of the list: the row's dot, and the lines that reach, leave or pass it. The row's status and
 * its chips say in words what the dot says, so none of it is read out.
 */
export function ListRowLines({ task, lines, width }: { task: TaskCard; lines: RowLines; width: number }) {
  return (
    <span className="lanes" style={{ width, "--lane-x": `${laneX(lines.dot)}px` } as CSSProperties} aria-hidden="true">
      <svg className="lanes__lines" viewBox={`0 0 ${width} 100`} preserveAspectRatio="none">
        {lines.up.map((link) => <path key={`up${link.from}-${link.to}`} d={upPath(link)} />)}
        {lines.down.map((link) => <path key={`down${link.from}-${link.to}`} d={downPath(link)} />)}
      </svg>
      <span className={`lanes__dot lanes__dot--${listStep(task)}`} />
    </span>
  );
}
