// The inbox's notification affordance. It does two things:
//  1. Supplies the nav's badge count reactively from the number of tasks in the inbox (`reads.loadInboxStanding`).
//  2. Asks again on every snapshot notification that can move the inbox (a write command returning, a
//     `store-changed` event) and raises one aggregated OS notification (the `notify_os` command) for the items
//     core says are **to be announced**, recording them so they never fire again.
//
// Which items those are is core's to say: a commented task with an unread comment, or a handed-over one not
// looked at since it came, that is not in the device-local persisted set (`mailboxNotified.ts` → the store's
// `mailbox_notified` table). Because that set survives restarts, the same judgment serves both the live path
// and the startup catch-up: an item that arrived while the app was closed is announced once on the next launch
// and never again. There is no first-load special case: a fresh store's set is empty, so the first launch
// simply announces what is eligible and records it.
//
// Properties to preserve:
//  - Asking core is async, so `running`/`queued` serialise it and fold repeated triggers into one.
//  - Recording is async too, so what this run has announced is held in memory as well: an answer read before the
//    record landed does not announce the same item twice.
//  - The badge counts the whole inbox, independent of read/seen state; only the notification is gated.
//  - The arrival sound belongs to the OS notification; the app has no beep of its own.
import { useSyncExternalStore } from "react";
import { getInboxDataGeneration, subscribe } from "./snapshot";
import { loadInboxStanding } from "./reads";
import { addNotified } from "./mailboxNotified";
import { t, tn } from "./i18n";
import { notifyOs } from "./osNotify";

/**
 * Of the ids core says are to be announced, the ones this run has not announced already. The caller announces
 * them once, aggregated, and adds them to both sets.
 */
export function arrivalsToAnnounce(arrivals: number[], announced: ReadonlySet<number>): number[] {
  return arrivals.filter((id) => !announced.has(id));
}

let count = 0;
const announced = new Set<number>(); // what this run has announced, whether or not the record has landed yet
let started = false;
let running = false;
let queued = false;
/** The domain generation the inbox was last recomputed for (a read-state-only notification does not recompute). */
let seenGeneration = -1;
const listeners = new Set<() => void>();

function emit(): void {
  for (const l of listeners) l();
}

async function recompute(): Promise<void> {
  if (running) {
    queued = true; // Triggers fired while running fold into a single rerun
    return;
  }
  running = true;
  try {
    const { total, arrivals } = await loadInboxStanding();
    const fresh = arrivalsToAnnounce(arrivals, announced);
    if (fresh.length > 0) {
      for (const id of fresh) announced.add(id);
      void notifyArrival(fresh.length);
      void addNotified(fresh);
    }
    if (count !== total) {
      count = total;
      emit();
    }
  } finally {
    running = false;
    if (queued) {
      queued = false;
      void recompute();
    }
  }
}

/**
 * Start the inbox controller, subscribing exactly once for the life of the app. Idempotent. Of all the snapshot
 * notifications, only those that **advance a generation the inbox depends on** cause a recompute: real data
 * being refetched (a write ack, `store-changed`, focus catch-up) and archiving (`notifyInboxChanged`). A
 * read-receipt `notifyDataChanged` — clicking an item as read, say — cannot change who is in the inbox, so it
 * must not set off a recompute.
 */
function start(): void {
  if (started) return;
  started = true;
  seenGeneration = getInboxDataGeneration();
  void recompute();
  subscribe(() => {
    const g = getInboxDataGeneration();
    if (g === seenGeneration) return;
    seenGeneration = g;
    void recompute();
  });
}

/** The nav's inbox badge count (how many tasks it holds). At 0 the caller shows no badge. */
export function useInboxCount(): number {
  start();
  return useSyncExternalStore(
    (fn) => {
      listeners.add(fn);
      return () => listeners.delete(fn);
    },
    () => count,
  );
}

// ───────────────────────── Announcing arrivals ─────────────────────────

/**
 * Announce an arrival through an OS notification — one of the two things Amenbo speaks up about, and
 * the one that is about records (`./osNotify` holds the delivery, the failure path and the other one).
 *
 * It is a count and names no single record, which is why a click on it opens the inbox.
 */
async function notifyArrival(n: number): Promise<void> {
  await notifyOs(t("mailbox.notifyTitle"), tn("mailbox.notifyBody", n));
}
