// **Which saved version a run moves to as it starts its next round** (`AMB-D-1236`).
//
// A run goes on the saved version it was started on, round after round, and moves to the newest saved
// one only back at its start (`take_up_newer`). Both places that say so — the build screen's bands
// (`../screens/AutomationHeldBy`) and the run pane's seats (`../shell/RunPicture`) — go by this one rule.

/** The saved version a run on version `current` moves to back at its start, if any: `saved`, the
 *  automation's newest saved version, where it is newer than the one the run points at. */
export function switchesTo(current: number | undefined, saved: number | undefined): number | undefined {
  if (current === undefined || saved === undefined) return undefined;
  return current < saved ? saved : undefined;
}
