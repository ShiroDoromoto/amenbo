// The order a launch's pane stands its desks in (`./RunPicture`'s `deskOrder`).
//
// **The order is kept by launch, for this window.** A launch is one pane (`AMB-D-1154`), and its desks
// come down when its project is left or the pane is turned to its terminal, and go up again for the
// same launch. Kept here, they come back in the order they stood in: a desk still there keeps its
// place, one gone since is taken out and the ones after it move up, and one come since is put at the
// end. Only the roles of the desks are kept, in their order — one list per launch, written over as the
// desks move, never longer than the launch has roles.
//
// **Nothing is kept past the app**: started again, a pane begins in the order its roles are defined in.
// And nothing is kept past the launch: one no longer going is forgotten (`./WorkspaceFace`), wherever
// the reader is looking when it ends.

const orders = new Map<number, readonly (number | null)[]>();

/** The roles of the desks the launch `launch`'s pane last stood, in their order; null where it stood none. */
export function deskOrderOf(launch: number): readonly (number | null)[] | null {
  return orders.get(launch) ?? null;
}

/** Keep `roles` as the order the launch `launch`'s pane stands its desks in. */
export function keepDeskOrder(launch: number, roles: readonly (number | null)[]): void {
  orders.set(launch, roles);
}

/** Forget the order of every launch but those in `live`, the launches still going. */
export function forgetDeskOrdersBut(live: Iterable<number>): void {
  const going = new Set(live);
  for (const launch of [...orders.keys()]) {
    if (!going.has(launch)) orders.delete(launch);
  }
}
