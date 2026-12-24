//! The SQLite truth-source engine.
//!
//! Each field write UPSERTs straight into its indexed read-model table: a single local store, so
//! SQLite's write serialisation is the total order and the last write to a field simply wins.
//!
//! This engine is the store's sole truth source: [`crate::store`] reads through [`read`]'s indexed
//! SQL and writes through [`write::WriteTx`] — **one logical operation = one transaction**, issued
//! straight against the read-model tables.
//!
//! [`hydrate`] raises a whole `Database` out of the read-model on demand, for a store already
//! migrated to this build's format: the parity tests take their in-memory oracle from it, and the
//! `seed` binary reads a seeded store back through it. Nothing in production calls it.

mod engine;
pub mod hydrate;
pub mod migrate;
pub mod outbox;
pub mod read;
pub mod record;
pub mod schema;
#[cfg(test)]
pub mod schema_frozen;
pub mod search;
pub mod sql;
#[cfg(test)]
mod tests;
pub mod write;

pub use engine::{
    at_rest_status, AtRestStatus,
    probe_format_stamp, probe_format_version, probe_is_database, probe_is_empty, probe_is_legacy_keyed,
    probe_is_populated, probe_live_projects,
    read_format_stamp, read_format_version, read_meta, FormatStamp,
    Result, RowChange,
    StoreEngine, StoreEngineError, CHANGE_FEED_RETAIN,
};
pub(crate) use engine::reader_waited_for;
use engine::FOLD_CASE;
pub use hydrate::hydrate_database;
pub use outbox::{events_since, outbox_head, EventRow, OutboxRow, OutboxSlice};
pub use read::{
    any_task, board_column_page, decision_edge_candidates, decision_page, due_span, first_tasks_by_due_day,
    grouped_list_page, hydrate_task_cards, list_task_ids,
    project_name, project_overview, status_bucket_ids,
    task_count, task_ids, task_title, waiting_on_start, BoardColumn, BoardColumnPage, DayTasks, DecisionOrder,
    DecisionPage, DecisionQuery, DecisionState, DependencyEnds, GroupedPage, GroupedQuery, Pin, ProjectRow,
    StatusBucketIds, TaskPage, TaskQuery, DUE_DAYS_MAX, DUE_DAY_FIRST, EDGE_CANDIDATES,
    GROUPED_PAGE,
};
pub use record::Record;
pub use write::WriteTx;

/// `store_meta` keys for the store-level singleton scalars (see [`StoreEngine::set_meta`]).
pub const META_SCHEMA_VERSION: &str = "schema_version";
/// The monotonic store **format version** scalar. Unlike the frozen `schema_version` ("1"),
/// this integer is bumped only by a migration that destroys old readers (drops/renames a column or
/// table the old side's read SQL needs), so a lagging binary can detect a store that a newer Amenbo
/// forward-migrated past what it understands. Written on the write-path open; **missing = v0**
/// (compat baseline — stores predating the guard, no flag day). See [`crate::model::FORMAT_VERSION`]
/// and [`engine::read_format_version`].
pub const META_FORMAT_VERSION: &str = "format_version";
/// The **app version** (semver) that stamped [`META_FORMAT_VERSION`] — what the too-new gate names when
/// it refuses a store this build cannot open. An app that stamped a format version is by
/// definition an app that can open a store at it, so this is the accurate thing to point a stranded user
/// at, and it needs no network to know. A store written before
/// this key existed carries none, and the gate falls back to "reinstall from the latest installer".
pub const META_FORMAT_VERSION_SET_BY: &str = "format_version_set_by";
