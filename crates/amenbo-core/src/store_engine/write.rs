//! The write seam: **one logical operation = one transaction**.
//!
//! [`crate::ops`] mutates the truth source by opening a [`WriteTx`], doing its reads and its UPSERTs
//! through it, and committing. A transaction covers the whole operation, so SQLite's own writer
//! exclusion is enough — the store needs no file lock to serialise writers.
//!
//! What the transaction guards, and what it deliberately does not:
//!
//! - **It guards the body UPSERTs, and only those.** One logical operation touches several rows (the
//!   `task` row plus its placement, its dependency edges, its dimension values …). Partial
//!   application — the task row written, the edges lost — leaves the store inconsistent, so the batch
//!   is all-or-nothing.
//! - **It guards read-then-write.** `add_task` reads the next id then INSERTs; `task move` scans
//!   sibling `order_key`s then UPDATEs. [`WriteTx::conn`] hands out the *same* connection the writes
//!   run on, so the read happens inside the transaction, and [`StoreEngine::transaction`] opens
//!   `BEGIN IMMEDIATE` so the write lock is held from `BEGIN` — no second writer can
//!   read the same high-water mark and take the same number.
//! - **It writes the change feed, in the same transaction.** Every record row the batch touched —
//!   including the ones only SQLite knows about, such as a child a constraint took — is collected by an
//!   `update_hook` and appended to `change_feed` inside the commit. That
//!   in-transaction ordering is the whole point: a committed change always has its feed rows, so the GUI
//!   reading the feed with a cursor can invalidate exactly what went stale instead of re-reading the
//!   store. It is **not an audit log**: the feed says *which rows moved*, for a machine, and
//!   carries no actor, no reason, no values.
//! - **It does not carry the activity append.** activity is a bounded viewing stream, not a system of
//!   record, and its ledger is a file, which cannot join a SQLite transaction. The ordering is settled:
//!   append **after the commit succeeds** — a crash before commit means the row
//!   never appears, a crash after commit means the row is lost. Never duplicated; it falls to the
//!   losing side. What the transaction holds is the *line*, not the append: an operation queues it
//!   with [`WriteTx::record_activity`], its id minted inside the transaction
//!   ([`WriteTx::mint_activity_id`]), and [`WriteTx::commit`] appends the queued lines to the engine's
//!   ledger once the SQLite commit has succeeded. A rolled-back batch drops its lines with the guard.
//!   The append lives in `commit` rather than in any one caller, so a path that opens
//!   [`StoreEngine::write`] itself carries its lines out exactly as `Store::write_one` does. An engine
//!   with no ledger named ([`StoreEngine::keep_activity_in`]) refuses the commit instead of dropping them.
//!
//! Failure needs no ceremony: return early with `?` and the guard drops before `commit()`, rolling the
//! whole batch back. That is what keeps a contended `SQLITE_BUSY` mid-batch from leaving a torn row
//! whose unwritten timestamp columns sit at their schema default `''` and break every read store-wide.

use rusqlite::types::Value;
use rusqlite::Connection;

use crate::model::AttachmentTarget;

use super::engine::{Result, StoreEngine, StoreEngineError};
use super::schema;
use super::schema::col;
use super::sql::Insert;

/// One logical operation's transaction on the truth source. Obtain it with [`StoreEngine::write`],
/// write through it, then [`commit`](Self::commit). Dropping it without committing rolls back. It
/// holds the engine alongside the transaction guard because the write methods run on the engine's
/// connection — the very connection the guard scopes — so a write issued through `WriteTx` is inside
/// the transaction by construction. There is no way to write through this type *outside* it.
pub struct WriteTx<'a> {
    engine: &'a StoreEngine,
    tx: rusqlite::Transaction<'a>,
    /// The projects this operation declared it touches — what [`commit`](Self::commit) stamps its
    /// version onto. A set: the same project named twice is one project, and the order is nobody's.
    /// `RefCell` because the write methods take `&self`, not because two threads reach it.
    projects: std::cell::RefCell<std::collections::BTreeSet<i64>>,
    /// **The language the reader chose**, for the sentences core writes into the store itself — the
    /// line a stopped run leaves on its task (`AMB-D-976`). Read off the config when the write opens,
    /// and kept as the text is, so changing the setting later rewrites nothing. A transaction nobody
    /// named one for — a test, a migration — writes English.
    language: String,
    /// The activity lines this operation earned, in the order it queued them — appended to the ledger
    /// by [`commit`](Self::commit), only after the SQLite commit succeeds
    /// ([`record_activity`](Self::record_activity)). `RefCell` for the same reason as `projects`.
    activity: std::cell::RefCell<Vec<crate::activity_log::Entry>>,
    /// The finished rounds this operation gathered ([`record_round`](Self::record_round)), and the steps
    /// of finished runs no round holds ([`record_loose`](Self::record_loose)) — written to the run log
    /// by [`commit`](Self::commit), only after the SQLite commit succeeds.
    rounds: std::cell::RefCell<Vec<crate::run_log::Round>>,
    /// The runs this operation deleted ([`forget_run`](Self::forget_run)) — whose folders in the run log
    /// [`commit`](Self::commit) removes, only after the SQLite commit succeeds.
    forgotten: std::cell::RefCell<Vec<crate::model::AutomationRun>>,
    /// The blob hashes the attachments this operation deleted pointed at ([`let_blobs_go`](Self::let_blobs_go))
    /// — what the store's write door hands to the reclaim once the commit succeeds.
    blobs_let_go: std::cell::RefCell<Vec<String>>,
    /// The clean rooms of the steps this operation closed ([`let_room_go`](Self::let_room_go)) — which
    /// [`commit`](Self::commit) removes, only after the SQLite commit succeeds.
    rooms: std::cell::RefCell<Vec<std::path::PathBuf>>,
}

impl<'a> WriteTx<'a> {
    /// Open the transaction (`BEGIN IMMEDIATE`). Called by [`StoreEngine::write`].
    fn begin(engine: &'a StoreEngine) -> Result<WriteTx<'a>> {
        let tx = engine.transaction()?;
        // Start with an empty change ledger, so what `commit` writes to the feed is this transaction's
        // rows and nothing else — a rolled-back batch leaves its collected rows behind, and they must not
        // be attributed to the next one.
        engine.take_changes();
        Ok(WriteTx {
            engine,
            tx,
            projects: Default::default(),
            language: "en".to_string(),
            activity: Default::default(),
            rounds: Default::default(),
            forgotten: Default::default(),
            blobs_let_go: Default::default(),
            rooms: Default::default(),
        })
    }

    /// Declare that this operation touches `project`, so [`commit`](Self::commit) moves that project's
    /// sync version (`AMB-D-582`). Say it **before** the mutation: a row the batch is about to delete can
    /// still name its project, and one about to be re-homed can still name the project it is leaving.
    ///
    /// The store interprets nothing here — as with the outbox's own `project` (`AMB-D-405`), the caller
    /// is the one that knows. The declaration the write door already makes for the reach guard
    /// (`store::write_reach::WriteTarget`) is where these come from, so there is no second thing for a new
    /// write path to remember.
    pub fn touches_project(&self, project: i64) {
        self.projects.borrow_mut().insert(project);
    }

    /// Say which language this transaction writes its own sentences in ([`language`](Self::language)).
    pub fn write_in(&mut self, language: &str) {
        self.language = language.to_string();
    }

    /// The language core words what it writes in, when the text is its own rather than somebody's.
    pub fn language(&self) -> &str {
        &self.language
    }

    /// The connection this transaction runs on — the **read half of a read-then-write**. Every
    /// `store_engine::read` helper takes `&Connection`, so `read::max_task_number(tx.conn())`
    /// reads inside the transaction, under the write lock taken at `BEGIN`.
    pub fn conn(&self) -> &Connection {
        self.engine.conn()
    }

    /// Write one field into its read-model column (registry-validated). See
    /// [`StoreEngine::set_field`].
    pub(crate) fn set_field(&self, dataset: &str, row: i64, col: &str, val: Value) -> Result<()> {
        self.engine.set_field(dataset, row, col, val)
    }

    /// Create or update a record as a batch of field writes. See [`StoreEngine::put_record`].
    pub(crate) fn put_record(&self, dataset: &str, id: i64, fields: &[(&str, Value)]) -> Result<()> {
        self.engine.put_record(dataset, id, fields)
    }

    /// Physically delete one record row. See [`StoreEngine::delete_record`].
    pub(crate) fn delete_record(&self, dataset: &str, id: i64) -> Result<()> {
        self.engine.delete_record(dataset, id)
    }

    /// Upsert a store-level singleton scalar **inside this transaction**. See [`StoreEngine::set_meta`].
    /// The activity sequence's file-only high-water mark rides here, so the id a deletion hands to
    /// the ledger is spent exactly when the deletion commits.
    pub fn set_meta(&self, key: &str, value: Option<&str>) -> Result<()> {
        self.engine.set_meta(key, value)
    }

    /// Take the next activity sequence number and mark it used **in this transaction**. A ledger line
    /// has no row in the DB, so the next `MAX(id)` would not see this id — without the high-water mark,
    /// two lines in a row would be handed the same id, breaking the `(at, source, id)` tie-break of the
    /// total order that merges the ledger with the comment tables. The mark commits together with the
    /// mutation that earned the line, so an id can never be handed out while the mutation rolls back
    /// (which would leave a gap).
    pub fn mint_activity_id(&self) -> Result<i64> {
        let id = super::read::next_activity_id(self.conn())?;
        self.set_meta(super::read::ACTIVITY_HIGH_WATER, Some(&id.to_string()))?;
        Ok(id)
    }

    /// Queue one activity line for this operation. The ledger is a file and cannot join the
    /// transaction, so the line is held here and [`commit`](Self::commit) appends it **after** the
    /// SQLite commit succeeds; on an earlier `?` it goes with the guard, so no line tells of a change
    /// that did not commit. Mint its id with [`mint_activity_id`](Self::mint_activity_id) inside this
    /// transaction.
    pub fn record_activity(&self, entry: crate::activity_log::Entry) {
        self.activity.borrow_mut().push(entry);
    }

    /// **Gather one finished round** of a run for the run log ([`crate::run_log`]): read out of the
    /// store now, as this transaction sees it, and written by [`commit`](Self::commit) **after** the
    /// SQLite commit succeeds — on an earlier `?` it goes with the guard. Called where a round is over:
    /// where the next one begins and where the run ends. An engine with no run log named gathers nothing,
    /// and a round that cannot be read is a `warn`, not a failed operation: the log is a copy.
    pub fn record_round(&self, run_id: i64, round_id: i64) {
        if self.engine.run_logs().is_none() {
            return;
        }
        match crate::run_log::Round::gather(self.conn(), run_id, round_id) {
            Ok(Some(round)) => self.rounds.borrow_mut().push(round),
            Ok(None) => {}
            Err(e) => tracing::warn!(run = run_id, round = round_id, error = %e, "run log: round not read; not written"),
        }
    }

    /// **Gather the steps of a finished run that no round holds** (`run_task_id` NULL) for the run log
    /// ([`crate::run_log::Round::gather_loose`]), written by [`commit`](Self::commit) as a round is.
    /// Called where the run ends, and where a finished run's are found with no file to let them go by.
    /// A run gathered once already in this operation is not gathered again, a run with none gathers
    /// nothing, and the rest is as [`record_round`](Self::record_round).
    pub fn record_loose(&self, run_id: i64) {
        if self.engine.run_logs().is_none()
            || self.rounds.borrow().iter().any(|r| r.round.is_none() && r.run.id == run_id)
        {
            return;
        }
        match crate::run_log::Round::gather_loose(self.conn(), run_id) {
            Ok(Some(loose)) => self.rounds.borrow_mut().push(loose),
            Ok(None) => {}
            Err(e) => tracing::warn!(run = run_id, error = %e, "run log: the steps no round holds not read; not written"),
        }
    }

    /// **Say a run is being deleted**, so [`commit`](Self::commit) removes its folder from the run log
    /// ([`crate::run_log::forget`]) **after** the SQLite commit succeeds — on an earlier `?` it goes with
    /// the guard and the folder stays with the run. Pass the run row as it stood: the folder is named by
    /// it ([`crate::run_log::dir_of`]). An engine with no run log has no folder to remove.
    pub fn forget_run(&self, run: &crate::model::AutomationRun) {
        if self.engine.run_logs().is_some() {
            self.forgotten.borrow_mut().push(run.clone());
        }
    }

    /// **Say a clean-room step was closed**, so [`commit`](Self::commit) removes its room
    /// ([`crate::tmpdir::clear_room`]) **after** the SQLite commit succeeds — on an earlier `?` it goes
    /// with the guard, and the room stays with the step that is still under way. An empty path is no room.
    pub fn let_room_go(&self, room: &str) {
        if !room.is_empty() {
            self.rooms.borrow_mut().push(std::path::PathBuf::from(room));
        }
    }

    /// **Say the attachments this operation deleted pointed at `hashes`** — what
    /// [`crate::ops::sweep_polymorphic`] hands back — for an operation deep inside another that has no
    /// return value to carry them up in (a run's old rounds and old runs let go as it ends). The store's
    /// write door takes them ([`take_blobs_let_go`](Self::take_blobs_let_go)) and reclaims the bytes
    /// nothing references any more **after** the commit; on an earlier `?` they go with the guard, and the
    /// rows they came from stay.
    pub(crate) fn let_blobs_go(&self, hashes: Vec<String>) {
        self.blobs_let_go.borrow_mut().extend(hashes);
    }

    /// The blob hashes this operation has let go of so far ([`let_blobs_go`](Self::let_blobs_go)), taken
    /// out of the guard — for the store's write door to reclaim once the commit succeeds. A transaction
    /// opened elsewhere drops them with the guard, and the full sweep (`Store::gc_blobs`) picks the bytes up.
    pub(crate) fn take_blobs_let_go(&self) -> Vec<String> {
        self.blobs_let_go.take()
    }

    /// The runs this operation has said it deleted so far, in order — for a test to read before the
    /// commit removes their folders.
    #[cfg(test)]
    pub(crate) fn forgotten_runs(&self) -> Vec<crate::model::AutomationRun> {
        self.forgotten.borrow().clone()
    }

    /// How many change-feed rows this operation has earned so far — what it will append to the feed when
    /// it commits, counted before the commit ([`StoreEngine::changes_pending`]), once per project it
    /// declared it touches. Read by an operation that deletes in bulk, to stop before the feed outruns its
    /// readers.
    pub(crate) fn feed_rows_pending(&self) -> i64 {
        let windows = self.projects.borrow().len().max(1);
        (self.engine.changes_pending() * windows) as i64
    }

    /// Where this engine's run log is kept, or `None` on an engine opened on its own (a test, a
    /// migration), which keeps none ([`record_round`](Self::record_round)).
    pub(crate) fn run_logs(&self) -> Option<&crate::run_log::Place> {
        self.engine.run_logs()
    }

    /// The rounds this operation has gathered so far, in order — for a test to read before the commit
    /// writes them.
    #[cfg(test)]
    pub(crate) fn queued_rounds(&self) -> Vec<crate::run_log::Round> {
        self.rounds.borrow().clone()
    }

    /// The rooms this operation has let go so far, in order — for a test to read before the commit
    /// removes them.
    #[cfg(test)]
    pub(crate) fn queued_rooms(&self) -> Vec<std::path::PathBuf> {
        self.rooms.borrow().clone()
    }

    /// The activity lines this operation has queued so far, in order — for a test to read before the
    /// commit appends them.
    #[cfg(test)]
    pub(crate) fn queued_activity(&self) -> Vec<crate::activity_log::Entry> {
        self.activity.borrow().clone()
    }

    /// Physically delete the `attachment` rows of `(target_type, target_id)`. See
    /// [`StoreEngine::delete_records_for_target`].
    pub(crate) fn delete_records_for_target(
        &self,
        target_type: AttachmentTarget,
        target_id: i64,
    ) -> Result<usize> {
        self.engine.delete_records_for_target(target_type, target_id)
    }

    /// Append one observation event to the outbox **inside this transaction** — the leak-free half
    /// of `AMB-D-367`. The event lands with the write that caused it or, on an earlier `?`/drop, not at
    /// all, so nobody is told of a change that did not commit. Unlike the change feed (drained from
    /// SQLite's `update_hook` at [`commit`](Self::commit)), the caller *composes* the event: it alone
    /// knows the actor, and — for an `update` — which of the six events the new state names. The store
    /// appends the row it is given and interprets none of its strings. See [`super::outbox`].
    pub fn emit_event(&self, event: &super::outbox::EventRow<'_>) -> Result<()> {
        super::outbox::append(&self.tx, event)
    }

    /// Commit the batch. Everything written through this guard lands together; on any earlier `?` the
    /// guard drops and none of it does. Consumes the guard, so a committed transaction cannot be
    /// written to again. **The change feed is written here, inside this transaction**: the rows SQLite
    /// reported to the `update_hook` while the batch ran are appended to `change_feed` just before the
    /// commit. A committed change therefore always has its feed rows — the feed cannot say less than the
    /// truth source does, which is what a reader keeping a screen current depends on (an append *after*
    /// the commit, which is what the activity ledger does deliberately, can lose the row and leave the
    /// screen wrong). The sync version of every project this operation declared it touches rides the same
    /// drain ([`stamp_project_versions`](Self::stamp_project_versions)), for the same reason.
    ///
    /// **The activity lines are appended here too, after the commit** — in the order they were queued, to
    /// the ledger the engine was opened with ([`StoreEngine::keep_activity_in`]). The append cannot fail
    /// the operation: the ledger is not the truth source ([`crate::activity_log::append`]). An engine with
    /// no ledger has nowhere to put them, so a batch that queued any is refused before it commits — in
    /// every build — rather than committed with its lines lost.
    ///
    /// **The rounds it gathered are written after the commit too** ([`record_round`](Self::record_round),
    /// [`record_loose`](Self::record_loose)),
    /// to the run log the engine was opened with ([`StoreEngine::keep_run_logs_in`]). Like the ledger, it
    /// cannot fail the operation ([`crate::run_log::write`]). **Then the folders of the runs it deleted
    /// are removed** ([`forget_run`](Self::forget_run)): a round of a run deleted in the same operation is
    /// not written, so nothing is left behind of it.
    ///
    /// **Last, the rooms of the clean-room steps it closed are removed** ([`let_room_go`](Self::let_room_go)).
    pub fn commit(self) -> Result<()> {
        // Copied out of the guard: `self.tx` is moved by the commit below, the ledger path outlives it.
        let engine = self.engine;
        let ledger = engine.activity_file();
        let activity = self.activity.take();
        let rounds = self.rounds.take();
        let forgotten = self.forgotten.take();
        let rooms = self.rooms.take();
        if ledger.is_none() && !activity.is_empty() {
            return Err(StoreEngineError::ActivityWithoutLedger(activity.len()));
        }
        self.write_change_feed()?;
        self.tx.commit().map_err(StoreEngineError::from)?;
        if let Some(path) = ledger {
            for entry in &activity {
                crate::activity_log::append(path, entry);
            }
        }
        if let Some(place) = engine.run_logs() {
            let gone = |run: &crate::model::AutomationRun| {
                forgotten.iter().any(|f| f.id == run.id && f.created_at == run.created_at)
            };
            for round in rounds.iter().filter(|r| !gone(&r.run)) {
                crate::run_log::write(place, round);
            }
            for run in &forgotten {
                crate::run_log::forget(place, run);
            }
        }
        for room in &rooms {
            crate::tmpdir::clear_room(room);
        }
        Ok(())
    }

    /// Drain the transaction's collected row changes into `change_feed` ([`append_to_change_feed`]).
    ///
    /// **Each instruction is stamped with the window it belongs to** — one row per project this operation
    /// declared it touches ([`touches_project`](Self::touches_project)), so a reader closed to one
    /// project can be handed its own changes without the row being asked afterwards, which a deletion
    /// makes impossible. A batch that declared none writes one unattributed row: store-wide bookkeeping
    /// moves no project's version and belongs to no window. The one operation that names two — a
    /// re-homing — therefore writes the instruction twice, once for the window that lost the row and once
    /// for the one that gained it; that is not a repeat, it is what each window saw.
    fn write_change_feed(&self) -> Result<()> {
        let changes = self.engine.take_changes();
        if changes.is_empty() {
            return Ok(());
        }
        // The windows this operation is in, or a single `None` — "no window" is a place too, and writing
        // it as one keeps the writer from having a second shape for the empty case.
        let windows: Vec<Option<i64>> = {
            let declared = self.projects.borrow();
            match declared.is_empty() {
                true => vec![None],
                false => declared.iter().map(|&p| Some(p)).collect(),
            }
        };
        let rows = append_to_change_feed(&self.tx, &changes, &windows)?;
        // The version is the carrier's number, so only a record moves it: a transaction that touched
        // nothing but this device's own tables is on the feed for the screen here and is nothing a copy
        // outside could re-read (`AMB-D-856`).
        if changes.iter().any(|c| schema::dataset(c.dataset).is_some()) {
            self.stamp_project_versions()?;
        }
        self.engine.trim_change_feed_if_due(&self.tx, rows)
    }

    /// Move the sync version of every project this operation declared it touches
    /// ([`touches_project`](Self::touches_project)) to the feed id this transaction just reached — the
    /// one number a reader outside the store asks to decide whether to re-send its window (`AMB-D-582`).
    ///
    /// Called from the drain, and so **only when the batch actually wrote a record row**: an operation
    /// that changed nothing leaves the version where it was, which is the whole of "no write, no move".
    /// A batch that wrote only this device's own tables leaves it too — those rows are on the feed for a
    /// reader here and travel on no road out ([`super::schema::FEED_PLAIN_TABLES`]), so a carrier sent to
    /// re-read its window would come back holding exactly what it already had. Taking the feed's own head
    /// rather than counting is what keeps the number from ever rewinding, and keeps a project's version
    /// below the store's.
    ///
    /// A project the batch has just deleted is skipped rather than stamped: the row would have no project
    /// to reference, and a version is an answer about a project that is still there. Whoever was watching
    /// it learns it is gone from the store's own version, which moved with this commit.
    ///
    /// Each project that moves also gets the **signal** that it did
    /// ([`signal_change`](Self::signal_change)), on this same transaction.
    fn stamp_project_versions(&self) -> Result<()> {
        let projects = self.projects.borrow();
        if projects.is_empty() {
            return Ok(());
        }
        let version = super::read::change_feed_head(self.conn())?;
        let at = crate::time::Timestamp::now().to_rfc3339_z();
        let pv = col::project_version::ALL;
        for &project in projects.iter() {
            if !super::read::record_exists(self.conn(), "project", project)? {
                continue;
            }
            Insert::into(pv.table)
                .set(pv.project_id, project)
                .set(pv.version, version)
                .on_conflict_update(pv.project_id)
                .sql()
                .execute(&self.tx)
                .map_err(StoreEngineError::from)?;
            self.signal_change(project, version, &at)?;
        }
        Ok(())
    }

    /// Put the **change signal** on the outbox for one project (`AMB-D-582`): `store.changed`, carrying
    /// the version and nothing else. It rides this transaction like every other event, so a committed
    /// change always has its signal — generation stays leak-free even though delivery is best-effort.
    ///
    /// This is the one event the **store composes**, and the exception is the point. Every other row on
    /// the outbox is built at an ops write point, which alone can say which of the six an `update` was and
    /// who drove it ([`super::outbox`]). This one is built here because what it says is the ledger's own
    /// fact — the version this transaction reached — and because being built here is what makes it reach
    /// every write, including the many no semantic name covers. What the seam cannot supply, the signal
    /// therefore does not claim: the stored actor is empty, and the mapping reads it back as none rather
    /// than as a guess.
    ///
    /// The version travels in the row's one scalar column (`new_state`) as decimal text. The store keeps
    /// that column without interpreting it, here as everywhere: what a scalar means is the event's, and
    /// reading it back apart is the payload mapping's.
    fn signal_change(&self, project: i64, version: i64, at: &str) -> Result<()> {
        self.emit_event(&super::outbox::EventRow {
            event: crate::lifecycle::name::STORE_CHANGED,
            record_id: project,
            actor: "",
            at,
            new_state: Some(&version.to_string()),
            project: Some(project),
            record: None,
            parent: None,
        })
    }
}

/// Write the row changes a transaction collected into `change_feed`, inside that transaction, once for
/// each of `windows` — and hand back how many feed rows that made. The one road onto the feed: an
/// operation's commit ([`WriteTx::commit`]) and a migration step's ([`super::migrate::run`]) both take it.
///
/// The feed's own INSERTs fire the hook too; they are filtered out at the source (`change_feed` is not a
/// registry table), so this cannot feed on itself. **The same `(dataset, row_id, op)` is written once**:
/// a record is written column by column ([`StoreEngine::set_field`]), so one `task update` reports the
/// same row to the hook once per field it touched — five UPDATEs where the reader has one thing to do,
/// re-read that one task. Collapsing repeats keeps the feed small without losing anything a reader could
/// act on. Distinct ops are *not* collapsed (an insert followed by a delete of the same id stays two
/// rows), and the order SQLite reported them in is kept, so "everything after id N" replays as it
/// happened.
pub(super) fn append_to_change_feed(
    conn: &Connection,
    changes: &[super::RowChange],
    windows: &[Option<i64>],
) -> Result<u64> {
    let feed = col::change_feed::ALL;
    let mut collapsed = std::collections::HashSet::new();
    let mut rows = 0u64;
    for c in changes {
        if !collapsed.insert((c.dataset, c.row_id, c.op)) {
            continue;
        }
        for window in windows {
            Insert::into(feed.table)
                .set(feed.dataset, c.dataset)
                .set(feed.row_id, c.row_id)
                .set(feed.op, c.op)
                .set_opt(feed.project, *window)
                .sql()
                .execute(conn)
                .map_err(StoreEngineError::from)?;
            rows += 1;
        }
    }
    Ok(rows)
}

impl StoreEngine {
    /// Open a write transaction: **one logical operation = one transaction**. See [`WriteTx`].
    pub fn write(&self) -> Result<WriteTx<'_>> {
        WriteTx::begin(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Value {
        Value::Text(s.to_string())
    }

    fn temp_store(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = amenbo_scratch::scratch(tag);
        let path = dir.join("store.sqlite");
        (dir, path)
    }

    /// A committed batch lands whole.
    #[test]
    fn write_commits_the_whole_batch() {
        let e = StoreEngine::open_in_memory().unwrap();

        let tx = e.write().unwrap();
        tx.put_record("task", 1, &[("title", text("hello")), ("status", text("todo"))]).unwrap();
        // The edge names both tasks, so both exist — the foreign keys on `task_id` /
        // `blocked_by_id` are deferred to commit, so the edge may be written before task 2 within the tx.
        tx.put_record("task", 2, &[("title", text("blocker"))]).unwrap();
        tx.put_record("task_dependency", 1, &[("task_id", text("1")), ("blocked_by_id", text("2"))])
            .unwrap();
        tx.commit().unwrap();

        let title: String =
            e.conn().query_row("SELECT title FROM task WHERE id=1", [], |r| r.get(0)).unwrap();
        let edges: i64 = e
            .conn()
            .query_row("SELECT count(*) FROM task_dependency WHERE task_id=1", [], |r| r.get(0))
            .unwrap();
        assert_eq!((title.as_str(), edges), ("hello", 1), "the task row and its dependency edge commit together");
    }

    /// The transaction guards the body UPSERTs. A failure partway — here the `UnknownColumn` a
    /// registry-violating write raises, but equally a contended `SQLITE_BUSY` or a disk error — returns
    /// through `?`, dropping the guard before `commit()`. Nothing partial survives: neither the task row
    /// nor the dependency edge written before the failure.
    #[test]
    fn write_rolls_back_a_partially_applied_operation() {
        let e = StoreEngine::open_in_memory().unwrap();

        let torn: Result<()> = (|| {
            let tx = e.write()?;
            tx.set_field("task", 1, "title", text("hello"))?;
            tx.set_field("task_dependency", 1, "task_id", text("1"))?;
            tx.set_field("task", 1, "does_not_exist", Value::Null)?; // fails here
            tx.commit()
        })();
        assert!(torn.is_err(), "the operation fails on the unknown column");

        let tasks: i64 =
            e.conn().query_row("SELECT count(*) FROM task WHERE id=1", [], |r| r.get(0)).unwrap();
        let edges: i64 = e
            .conn()
            .query_row("SELECT count(*) FROM task_dependency WHERE task_id=1", [], |r| r.get(0))
            .unwrap();
        assert_eq!((tasks, edges), (0, 0), "no half-applied operation is left behind");
    }

    fn a_round(run_id: i64) -> crate::run_log::Round {
        crate::run_log::Round {
            run: crate::model::AutomationRun { id: run_id, ..Default::default() },
            round: Some(crate::model::AutomationRunTask { id: 1, run_id, seq: 1, ..Default::default() }),
            steps: vec![],
            defs: vec![],
            files: vec![],
        }
    }

    /// A gathered round is written to the run log once the batch commits, and a batch that rolls back
    /// writes nothing.
    #[test]
    fn a_gathered_round_is_written_after_the_commit_and_not_on_a_rollback() {
        let dir = amenbo_scratch::scratch("write-run-log");
        let place = crate::run_log::Place { runs: dir.join("runs"), blobs: dir.join("blobs") };
        let mut e = StoreEngine::open_in_memory().unwrap();
        e.keep_run_logs_in(place.clone());

        {
            let tx = e.write().unwrap();
            tx.rounds.borrow_mut().push(a_round(1));
        }
        assert!(!place.runs.exists(), "a rolled-back batch writes no round");

        let tx = e.write().unwrap();
        tx.rounds.borrow_mut().push(a_round(2));
        tx.commit().unwrap();
        let folder = crate::run_log::dir_of(&place.runs, &a_round(2).run);
        assert!(folder.join(crate::run_log::round_file_name(1)).exists(), "written once committed");

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A room let go is removed once the batch commits, and a batch that rolls back leaves it.
    #[test]
    fn a_room_let_go_is_removed_after_the_commit_and_not_on_a_rollback() {
        let room = crate::tmpdir::room_path().unwrap();
        crate::tmpdir::make_room(&room).unwrap();
        std::fs::write(room.join("k7f2q9.md"), "handed").unwrap();
        let e = StoreEngine::open_in_memory().unwrap();

        {
            let tx = e.write().unwrap();
            tx.let_room_go(room.to_str().unwrap());
        }
        assert!(room.is_dir(), "a rolled-back batch leaves the room to its step");

        let tx = e.write().unwrap();
        tx.let_room_go(room.to_str().unwrap());
        tx.let_room_go("");
        tx.commit().unwrap();
        assert!(!room.exists(), "removed once committed");
    }

    /// Dropping the guard without committing rolls back — the plain-`?` early return above relies on
    /// exactly this, so it is worth pinning on its own.
    #[test]
    fn write_rolls_back_when_dropped_without_commit() {
        let e = StoreEngine::open_in_memory().unwrap();

        {
            let tx = e.write().unwrap();
            tx.set_field("task", 1, "title", text("hello")).unwrap();
        }

        let n: i64 =
            e.conn().query_row("SELECT count(*) FROM task WHERE id=1", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0, "an uncommitted transaction leaves nothing");
    }

    /// `BEGIN IMMEDIATE`. Structural proof, no timing — SQLite reports `Write` at `BEGIN`
    /// only under IMMEDIATE/EXCLUSIVE; a DEFERRED transaction sits at `None` until its first statement.
    /// Without it a read-then-write (`next_id` → INSERT) would take `SQLITE_BUSY` on the read→write
    /// upgrade, where SQLite deliberately refuses to run the busy handler.
    #[test]
    fn write_takes_the_write_lock_at_begin() {
        let e = StoreEngine::open_in_memory().unwrap();
        let tx = e.write().unwrap();
        assert_eq!(
            e.conn().transaction_state(None::<&str>).unwrap(),
            rusqlite::TransactionState::Write,
            "the write lock is held at BEGIN, not deferred to the first write"
        );
        drop(tx);
    }

    /// A write the lock is held against is told apart from a write that is wrong. The test below retries
    /// on the first and fails on the second, so the two must not read alike: were `is_contention` to stop
    /// recognising a held lock, that retry would quietly become no retry, and the flake it answers would
    /// be back with nothing saying why.
    ///
    /// The waiting is taken out of it on purpose — `busy_timeout(0)` makes the refusal immediate, so what
    /// is asserted is the code SQLite returns and not how long anything sat for it.
    #[test]
    fn a_write_the_lock_is_held_against_reads_as_contention() {
        let (dir, path) = temp_store("write-contention");
        let holder = StoreEngine::open(&path).unwrap();
        let other = StoreEngine::open(&path).unwrap();
        other.conn().busy_timeout(std::time::Duration::from_secs(0)).unwrap();

        let held = holder.write().unwrap();
        // `match` and not `expect_err`: the Ok side is a live transaction guard, which carries no Debug
        // for a failure message to print.
        let refused = match other.write() {
            Ok(_) => panic!("the other connection holds the write lock, so this must be refused"),
            Err(e) => e,
        };
        assert!(refused.is_contention(), "a held write lock reads as contention, got: {refused}");
        drop(held);

        // The other side of the telling-apart, and a SQLite refusal too rather than some other variant:
        // nesting a transaction on one connection is `SQLITE_ERROR`, which must not read as a lock to
        // wait out — a caller that retried it would retry for ever.
        let outer = other.write().unwrap();
        let nested = match other.write() {
            Ok(_) => panic!("a write cannot open inside another on one connection"),
            Err(e) => e,
        };
        assert!(!nested.is_contention(), "a rejected statement is not contention, got: {nested}");
        drop(outer);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// What the reader is told when the store is held. `store_busy` says wait and do it again;
    /// `storage_error` — which is what every other engine failure rounds to — says the store gave way,
    /// restart and send the log. Getting the second for a lock that clears in milliseconds sends somebody
    /// to the log directory over nothing, so the code is asserted here at the crossing every write takes
    /// (`store::Store`'s `self.engine.write()?`).
    #[test]
    fn a_contended_write_reaches_the_reader_as_store_busy() {
        let (dir, path) = temp_store("write-busy-code");
        let holder = StoreEngine::open(&path).unwrap();
        let other = StoreEngine::open(&path).unwrap();
        other.conn().busy_timeout(std::time::Duration::from_secs(0)).unwrap();

        let held = holder.write().unwrap();
        let refused = match other.write() {
            Ok(_) => panic!("the other connection holds the write lock, so this must be refused"),
            Err(e) => crate::error::Error::from(e),
        };
        assert_eq!(refused.code(), "store_busy", "a held store is busy, not broken: {refused}");
        drop(held);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The reason the operation and its read must share one `BEGIN IMMEDIATE` transaction: two writers
    /// each computing `next_id` and INSERTing must not take the same id — which *is* the
    /// conversational number. SQLite's writer exclusion is per-transaction, so the read has to be *in*
    /// the transaction. Two connections to one file stand in for the CLI + GUI pair.
    #[test]
    fn concurrent_writers_never_take_the_same_number() {
        const WRITERS: i64 = 4;
        const EACH: i64 = 5;
        // What a contended `BEGIN IMMEDIATE` is allowed to do, and what this test is not about. The
        // connection's `busy_timeout` waits 5s for the lock and then refuses: the store saying to ask
        // again, not a defect. This test's subject is the numbering, so it asks again and keeps that
        // assertion. Bounded rather than a bare loop, so a store that never opens fails the test instead
        // of hanging in it. Windows is where the wait actually runs out — its disk is slow enough under
        // a loaded runner that four writers in a tight loop can hold each other past five seconds. No
        // shape a user drives it in comes near that: eight `task add` processes at once all land inside
        // the wait (`cli_e2e_store`).
        const TRIES: usize = 6;
        let (dir, path) = temp_store("write-number");
        // Open once up front: opening runs migrations, which would themselves contend for the lock.
        StoreEngine::open(&path).unwrap();

        std::thread::scope(|s| {
            for w in 0..WRITERS {
                let path = path.clone();
                s.spawn(move || {
                    let e = StoreEngine::open(&path).unwrap();
                    for i in 0..EACH {
                        let mut left = TRIES;
                        let tx = loop {
                            match e.write() {
                                Ok(tx) => break tx,
                                Err(err) if err.is_contention() && left > 1 => left -= 1,
                                Err(err) => panic!("w{w}-{i} could not open a write in {TRIES}: {err}"),
                            }
                        };
                        let next = super::super::read::next_id(tx.conn(), "task").unwrap();
                        tx.put_record(
                            "task",
                            next,
                            &[("title", text(&format!("w{w}-{i}")))],
                        )
                        .unwrap();
                        tx.commit().unwrap();
                    }
                });
            }
        });

        let e = StoreEngine::open(&path).unwrap();
        let mut stmt = e.conn().prepare("SELECT id FROM task ORDER BY id").unwrap();
        let numbers: Vec<i64> =
            stmt.query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
        drop(stmt);
        assert_eq!(
            numbers,
            (1..=WRITERS * EACH).collect::<Vec<_>>(),
            "every writer read the next id under the write lock, so the numbers are dense and unique"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Two logical operations cannot nest on one connection: SQLite has no nested transactions, and a
    /// silent nesting would let the inner `commit()` publish the outer operation's half-written rows.
    /// The failure is loud.
    #[test]
    fn a_second_write_on_the_same_engine_is_refused() {
        let e = StoreEngine::open_in_memory().unwrap();
        let outer = e.write().unwrap();
        assert!(e.write().is_err(), "a write transaction cannot be opened inside another");
        drop(outer);
    }

    fn line(tx: &WriteTx<'_>, title: &str) -> crate::activity_log::Entry {
        crate::activity_log::Entry {
            id: tx.mint_activity_id().unwrap(),
            at: crate::time::Timestamp::now(),
            actor: Some(crate::model::ActorKind::Ai),
            project: None,
            task: None,
            decision: None,
            event: crate::activity_log::event::task_created(title),
        }
    }

    /// A path that opens the write itself — not through `Store::write_one` — still carries its queued
    /// lines out: `commit` appends them to the engine's ledger, in the order they were queued.
    #[test]
    fn a_commit_appends_its_queued_lines_to_the_engines_ledger() {
        let dir = amenbo_scratch::scratch("write-commit-activity");
        let ledger = dir.join(crate::activity_log::FILE_NAME);
        let mut e = StoreEngine::open_in_memory().unwrap();
        e.keep_activity_in(ledger.clone());

        let tx = e.write().unwrap();
        let (first, second) = (line(&tx, "first"), line(&tx, "second"));
        let ids = (first.id, second.id);
        tx.record_activity(first);
        tx.record_activity(second);
        tx.commit().unwrap();

        let got: Vec<_> = crate::activity_log::read(&ledger)
            .into_iter()
            .map(|l| (l.id, l.event["title"].clone()))
            .collect();
        assert_eq!(
            got,
            vec![(ids.0, serde_json::json!("first")), (ids.1, serde_json::json!("second"))]
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// An engine nobody named a ledger for refuses a commit that queued lines — in every build, not
    /// only under `debug_assert!` — and the batch rolls back with them, the minted id included.
    #[test]
    fn a_commit_with_lines_and_no_ledger_is_refused_and_rolls_back() {
        let e = StoreEngine::open_in_memory().unwrap();

        let tx = e.write().unwrap();
        let entry = line(&tx, "nowhere");
        let minted = entry.id;
        tx.record_activity(entry);
        let refused = tx.commit();
        assert!(
            matches!(refused, Err(StoreEngineError::ActivityWithoutLedger(1))),
            "the lines are refused, not dropped: {refused:?}"
        );

        let next = super::super::read::next_activity_id(e.conn()).unwrap();
        assert_eq!(next, minted, "the refused batch did not commit, so its id is not spent");
    }
}
