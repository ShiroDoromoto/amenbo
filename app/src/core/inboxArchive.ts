// The seam for inbox items archived (dismissed) on this device. Per-device, never-synced state,
// read and written through core (Tauri commands) into the unified store's inbox_archive table —
// the same shape as read receipts (readReceipts.ts). Ids are task primary keys (number). This is
// not Project.archived (archiving a project in the store): it is only a display filter for the inbox.
// The archive is read a page at a time by reads.ts. Outside Tauri (plain browser = mock) these are no-ops: the mock
// has no archive.
import { inTauri } from "./snapshot";
import { invoke } from "./ipc";

/** Archive an inbox item (drop it from the list). */
export async function archiveInboxItem(taskId: number): Promise<void> {
  if (!inTauri()) return;
  await invoke<void>("inbox_archive", { taskId });
}

/** Unarchive an inbox item (put it back in the inbox). */
export async function unarchiveInboxItem(taskId: number): Promise<void> {
  if (!inTauri()) return;
  await invoke<void>("inbox_unarchive", { taskId });
}
