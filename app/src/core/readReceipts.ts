// The seam for last-seen state. It is per-device and never synced, and core (through Tauri commands) reads and
// writes it in the store's `read_receipt` table — not in localStorage. The inbox's unread marks and the freshness
// of its badge both rest on it. Outside Tauri (a plain browser, the mock) it returns empty and no-ops:
// the mock has no notion of "seen".
import { inTauri } from "./snapshot";
import { invoke } from "./ipc";
import type { ReadReceipts } from "../mock/types";

const EMPTY: ReadReceipts = { tasks: {}, mailboxLastSeen: null };

/** Mark a task as seen (when its detail pane is opened). Returns the whole updated state. */
export async function markTaskSeen(taskId: number): Promise<ReadReceipts> {
  if (!inTauri()) return EMPTY;
  return invoke<ReadReceipts>("mark_task_seen", { taskId });
}

/** Mark the whole inbox as seen (when the inbox view is opened). Returns the whole updated state. */
export async function markMailboxSeen(): Promise<ReadReceipts> {
  if (!inTauri()) return EMPTY;
  return invoke<ReadReceipts>("mark_mailbox_seen");
}
