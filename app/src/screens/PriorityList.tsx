// **The roles of an automation in their ranking** (`AMB-D-1267`): one row a role, a grip, its number,
// its icon and its name, the top first, moved by a drag or one place at a time by its two chevrons. The list alone
// scrolls, held to a height of its own, and flows while a row is held against its top or bottom edge
// (`../core/edgeScroll`).
//
// **It holds no write of its own.** It is handed the roles in their ranking and says the order a
// reader asked for (`onOrder`), every role named once; who it is said to is the caller's. The build
// screen writes it to the draft at once (`./AutomationSettings`), and a run's pane holds it until
// "Apply".
//
// **A drag is made of pointer events** (`AMB-D-775`): a press on a row becomes a drag once it has
// travelled (`../core/pointerDrag`), and the rows move under the hand as it goes, so what is seen is
// the order a release would ask for. The moves and the release are heard on the document, as the
// pane order's are (`../shell/PaneOrder`): the held row is moved within the list as the order
// changes, which cuts a listener or a capture on it off, and the release often falls between rows or
// below the list after it has flowed. A release where the order is as it was asks nothing, and a drag
// the system takes away puts it back.
import { useEffect, useRef, useState } from "react";
import type { PointerEvent as ReactPointerEvent } from "react";
import { draggedFar, type Point } from "../core/pointerDrag";
import { flowEdges } from "../core/edgeScroll";
import { landing } from "../shell/rowDrag";
import { t } from "../core/i18n";
import { RoleIcon } from "./AutomationRoles";

/** One role as the list draws it. */
export type RankedRole = { id: number; name: string; icon?: string | null };

/** The attribute a row is found by under the pointer, holding the role's id. */
const ROW = "data-priority-row";

function rowId(row: HTMLElement): number | null {
  const id = Number(row.dataset.priorityRow);
  return Number.isInteger(id) ? id : null;
}

/** `ids` with `moved` put on `side` of `target`. */
function movedBeside(ids: readonly number[], moved: number, target: number, side: "before" | "after"): number[] {
  const rest = ids.filter((id) => id !== moved);
  const at = rest.indexOf(target);
  if (at < 0 || rest.length === ids.length) return [...ids];
  rest.splice(side === "before" ? at : at + 1, 0, moved);
  return rest;
}

/** `ids` with the one at `at` swapped with the one at `to`, or as they are where `to` is off the list. */
function swapped(ids: readonly number[], at: number, to: number): number[] | null {
  if (to < 0 || to >= ids.length) return null;
  const next = [...ids];
  [next[at], next[to]] = [next[to], next[at]];
  return next;
}

function same(a: readonly number[], b: readonly number[]): boolean {
  return a.length === b.length && a.every((id, i) => id === b[i]);
}

export function PriorityList({ roles, onOrder }: {
  /** The roles in their ranking, the top first. */
  roles: readonly RankedRole[];
  /** The order the reader asked for, every role by id, the top first. */
  onOrder: (roleIds: number[]) => void;
}) {
  const given = roles.map((role) => role.id);
  // The order a drag has moved the rows to, while one is held. Otherwise the rows stand as given.
  const [dragged, setDragged] = useState<number[] | null>(null);
  const [heldId, setHeldId] = useState<number | null>(null);
  const press = useRef<{ id: number; from: Point; dragging: boolean; start: number[] } | null>(null);
  // The order the rows are moved to, read at the release: the state is a frame behind the hand.
  const moved = useRef<number[] | null>(null);
  const latest = useRef<Point>({ x: 0, y: 0 });
  const pending = useRef<number | null>(null);
  const order = dragged ?? given;
  const byId = new Map(roles.map((role) => [role.id, role] as const));

  // Ends the press now held, taking its listeners off the document; nothing while none is held.
  const stopPress = useRef<(() => void) | null>(null);

  // A press outliving the list would leave listeners on the document and a frame loop scrolling a
  // list that is gone.
  useEffect(() => () => stopPress.current?.(), []);

  // The fences a held row needs (`../shell/Sidebar`): the webview's own menu takes the pointer away
  // mid-drag, and dragging across the rows selects their text.
  useEffect(() => {
    if (heldId === null) return;
    const block = (e: Event) => e.preventDefault();
    document.addEventListener("contextmenu", block, true);
    document.body.classList.add("dragging-row");
    return () => {
      document.removeEventListener("contextmenu", block, true);
      document.body.classList.remove("dragging-row");
    };
  }, [heldId]);

  // Where the held row stands now, from wherever the pointer is: run from the frame a move asked for,
  // and on every frame the list scrolled under a hand holding still.
  const retest = () => {
    const held = press.current;
    if (held?.dragging !== true) return;
    const to = landing(held.id, latest.current, ROW, rowId);
    if (to === null) return;
    const now = moved.current ?? held.start;
    const next = movedBeside(now, held.id, to.id, to.side);
    if (same(next, now)) return;
    moved.current = next;
    setDragged(next);
  };

  const onDown = (e: ReactPointerEvent<HTMLElement>, id: number) => {
    // The primary button alone, and not on the chevrons, which are pressed rather than dragged.
    if (e.button !== 0 || (e.target instanceof Element && e.target.closest("button") !== null)) return;
    stopPress.current?.();
    press.current = { id, from: { x: e.clientX, y: e.clientY }, dragging: false, start: given };
    latest.current = { x: e.clientX, y: e.clientY };
    const move = (ev: PointerEvent) => {
      const held = press.current;
      if (held === null) return;
      latest.current = { x: ev.clientX, y: ev.clientY };
      if (!held.dragging) {
        if (!draggedFar(held.from, latest.current)) return;
        held.dragging = true;
        setHeldId(held.id);
        setDragged(held.start);
      }
      ev.preventDefault();
      if (pending.current !== null) return;
      pending.current = requestAnimationFrame(() => {
        pending.current = null;
        retest();
      });
    };
    const up = (ev: PointerEvent) => {
      const held = press.current;
      latest.current = { x: ev.clientX, y: ev.clientY };
      if (held?.dragging === true) retest();
      const asked = held?.dragging === true ? moved.current : null;
      stopPress.current?.();
      if (held !== null && asked !== null && !same(asked, held.start)) onOrder(asked);
    };
    const cancel = () => stopPress.current?.();
    const stopFlow = flowEdges(() => (press.current?.dragging === true ? latest.current : null), retest);
    stopPress.current = () => {
      document.removeEventListener("pointermove", move);
      document.removeEventListener("pointerup", up);
      document.removeEventListener("pointercancel", cancel);
      stopFlow();
      if (pending.current !== null) cancelAnimationFrame(pending.current);
      pending.current = null;
      press.current = null;
      moved.current = null;
      stopPress.current = null;
      setHeldId(null);
      setDragged(null);
    };
    document.addEventListener("pointermove", move);
    document.addEventListener("pointerup", up);
    document.addEventListener("pointercancel", cancel);
  };

  const step = (at: number, to: number) => {
    const next = swapped(given, at, to);
    if (next !== null) onOrder(next);
  };

  return (
    <ol className="priolist" aria-label={t("auto.side.priorityList")}>
      {order.map((id, at) => {
        const role = byId.get(id);
        if (role === undefined) return null;
        return (
          <li
            key={id}
            className={`priolist__row${heldId === id ? " priolist__row--held" : ""}`}
            data-priority-row={id}
            onPointerDown={(e) => onDown(e, id)}
          >
            <svg className="priolist__grip" width="10" height="14" viewBox="0 0 12 16" aria-hidden="true">
              <g fill="currentColor">
                <circle cx="3" cy="3" r="1.5" /><circle cx="9" cy="3" r="1.5" />
                <circle cx="3" cy="8" r="1.5" /><circle cx="9" cy="8" r="1.5" />
                <circle cx="3" cy="13" r="1.5" /><circle cx="9" cy="13" r="1.5" />
              </g>
            </svg>
            <span className="priolist__rank">{at + 1}</span>
            <RoleIcon role={role} size={12} />
            <span className="priolist__name">{role.name}</span>
            <button
              type="button"
              className="priolist__step"
              aria-label={t("auto.side.priorityUp")}
              disabled={at === 0}
              onClick={() => step(at, at - 1)}
            >
              <svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
                <path d="M3 9l4-4 4 4" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
            </button>
            <button
              type="button"
              className="priolist__step"
              aria-label={t("auto.side.priorityDown")}
              disabled={at === order.length - 1}
              onClick={() => step(at, at + 1)}
            >
              <svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
                <path d="M3 5l4 4 4-4" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
            </button>
          </li>
        );
      })}
    </ol>
  );
}

/** The roles of an automation in their ranking: by number, any not numbered after, as defined. */
export function rankedRoles<R extends { priority?: number }>(roles: readonly R[]): R[] {
  return roles
    .map((role, at) => ({ role, at }))
    .sort((a, b) => (a.role.priority ?? Infinity) - (b.role.priority ?? Infinity) || a.at - b.at)
    .map(({ role }) => role);
}
