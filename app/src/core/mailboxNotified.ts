// The seam for the mailbox's notified set: the inbox items this device has already raised an OS
// notification for. Per-device, never-synced state, written through core (a Tauri command) into the
// unified store's `mailbox_notified` table — the same shape as the inbox archive (inboxArchive.ts).
// Ids are task primary keys (number).
//
// It is what makes an arrival announce exactly once: core leaves the ids in it out of what it says is
// to be announced (`inbox_standing`), and the mailbox appends to it each time it announces. Outside
// Tauri (plain browser = mock) this is a no-op.
import { inTauri } from "./snapshot";
import { invoke } from "./ipc";

/** Record that these ids have now been notified (idempotent, batched). */
export async function addNotified(taskIds: number[]): Promise<void> {
  if (!inTauri() || taskIds.length === 0) return;
  await invoke<void>("mailbox_notified_add", { taskIds });
}
