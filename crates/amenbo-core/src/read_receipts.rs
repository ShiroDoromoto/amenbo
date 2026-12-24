//! Last-seen (read-receipt) state: **per-device, never synced**. It drives the mailbox's unread mark
//! ([`crate::store_engine::read::inbox_page`]) and the freshness of the badge.
//!
//! **It is persisted in the store's `read_receipt` table plus a `store_meta` scalar.** Reading and writing
//! it is [`crate::store::Store`]'s job — `read_receipts` / `mark_task_seen` / `mark_mailbox_seen` /
//! `retain_live_read_receipts` (implemented in [`crate::overview`]). This type is the **in-memory value**,
//! cut loose from any of that.
//!
//! A task is keyed by its `i64` primary key. Being unsynced device state is no reason to spell the same
//! identifier as a different type.
//!
//! Times are RFC3339 UTC strings: in `z` form, lexicographic order *is* chronological order.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// This device's read-receipt state. The fields serialise as camelCase (the same on the GUI seam and in
/// JSON files).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadReceipts {
    /// Per task (by primary key), when it was last looked at (RFC3339 UTC). Updated when the detail pane
    /// is opened; a comment whose `created_at` is newer than this counts as unread. It crosses to the GUI
    /// as JSON, so the keys arrive as decimal strings (a JSON object key is always a string).
    #[serde(default)]
    pub tasks: BTreeMap<i64, String>,
    /// When the mailbox as a whole was last looked at. Updated when the mailbox view is opened — this is
    /// what keeps the unread badge fresh.
    #[serde(default)]
    pub mailbox_last_seen: Option<String>,
}
