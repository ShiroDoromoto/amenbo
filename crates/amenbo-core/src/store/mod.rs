//! Local persistence. **The engine (SQLite) is the truth source.**
//!
//! Every write goes through one of `Store`'s write wrappers (`add_task` / `set_task_status` …), which
//! opens `BEGIN IMMEDIATE`, lets [`crate::ops`] do its reads and writes inside it, and commits — i.e.
//! **one logical operation = one transaction**. Reads likewise hit the engine's indexed SQL directly.
//!
//! **`Store` keeps no in-memory `Database`.** Mutations land on the truth source itself, so there is no
//! lost-update window. **Exclusion is left to SQLite**: writers serialize per transaction (milliseconds)
//! and `busy_timeout` absorbs the wait. Nothing serializes a whole process, so the CLI can still write
//! while the GUI is open.
//!
//! JSON is not the truth source; it is a projection `export` can emit at any time.
//!
//! The module is split by concern:
//! - [`open`]    — open / open_read / init (issuing the identity, assembling genesis).
//! - [`persist`] — the write path (the one-operation-one-transaction write wrappers, config writeout).
//! - [`read`]    — list_tasks / read_model (serving reads from indexed SQL).
//!
//! backup / restore live outside `Store`, in [`crate::archive`]. That is the only road that replaces the
//! truth source — it goes through the manifest, the version gate, the version chain and stage-and-swap —
//! and there is deliberately no short path that drops a raw snapshot back in place.

use std::fs;
use std::path::Path;

use crate::config::{Config, Paths};
use crate::error::Result;
use crate::identity::Identity;
use crate::store_engine::schema::col;
use crate::store_engine::sql::{Exists, Select, Sql};
use crate::store_engine::StoreEngine;

mod hard_erase;
pub(crate) mod open;
mod owner;
mod persist;
mod read;
mod write_reach;
#[cfg(test)]
mod tests;

pub use hard_erase::{HardEraseReport, HardEraseTarget};
pub use read::SyncChanges;

/// Result of the read-only integrity check run at startup. Computed once in `open` when
/// `config.startup_integrity_check` is on; the CLI/GUI surfaces any problem as a warning. Inspection
/// only — no side effects.
#[derive(Clone, Debug, serde::Serialize)]
pub struct StartupHealth {
    /// The read-only integrity findings (orphaned or dangling references, tampered signatures, …).
    pub doctor: crate::validate::DoctorResult,
}

impl StartupHealth {
    /// Whether there is anything worth showing (any doctor issue).
    pub fn has_warnings(&self) -> bool {
        !self.doctor.issues.is_empty()
    }
}

/// A snapshot of this store's version / format state. It is what `doctor`, `--version` and
/// `agent --json` show to answer "how far can this build open the store?" and "is there an update?".
/// Update detection rests on a single upstream `latest.json`; detecting a store whose format has moved
/// ahead of this build is `format_version`'s job.
#[derive(Clone, Debug, serde::Serialize)]
pub struct VersionStatus {
    /// Version of the running binary ([`crate::agent::VERSION`]).
    pub app_version: &'static str,
    /// The monotonic `format_version` the store records (0 = the pre-guard baseline).
    pub format_version: i64,
    /// The highest format version this binary can open ([`crate::model::FORMAT_VERSION`]).
    pub max_supported_format: i64,
    /// **An update is available** — the version in the published `latest.json` is newer than
    /// `app_version`. `version_status()` on its own always reports `false` (it is local and does no
    /// network I/O); this only goes true via [`VersionStatus::with_upstream`].
    pub update_available: bool,
    /// The version to update to (what `update_available` rests on), for display. `None` = no update.
    pub newer_version: Option<String>,
    /// The latest version upstream (the published `latest.json`) announces — display and call-to-action
    /// material. `None` = the update check is disabled, was not fetched, or failed, or upstream was never
    /// folded in (plain `version_status()`). If it is newer than `app_version`,
    /// [`VersionStatus::with_upstream`] raises `update_available`.
    pub latest_version: Option<String>,
}

impl VersionStatus {
    /// Fold in upstream `latest.json` ([`crate::update_check::LatestRelease`]) and raise
    /// `update_available` / `newer_version`. With `upstream=None` (check disabled, not fetched, or
    /// failed) the answer stays "no update" — this stays pure and offline. Doing the lookup
    /// ([`crate::update_check::check`]) is the caller's job: `version_status()` is also called on the hot
    /// pre-command path, so network I/O is opt-in rather than baked in here.
    #[must_use]
    pub fn with_upstream(mut self, upstream: Option<&crate::update_check::LatestRelease>) -> Self {
        self.latest_version = upstream.map(|r| r.version.clone());
        // The upstream version only counts as an update when it is newer than `app_version` (we keep
        // `latest_version` either way, as information).
        self.newer_version = self
            .latest_version
            .as_deref()
            .filter(|v| version_is_newer(v, self.app_version))
            .map(str::to_string);
        self.update_available = self.newer_version.is_some();
        self
    }
}

/// Loosely parse a version string into `(major, minor, patch)`. Pre-release / build metadata (anything
/// after `-` or `+`) is ignored. Unparsable input yields `None` — incomparable, so callers can fall back
/// to the safe answer ("not newer").
///
pub(crate) fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let core = v.split(['-', '+']).next().unwrap_or(v);
    let mut it = core.split('.');
    let major = it.next()?.trim().parse().ok()?;
    let minor = it.next().unwrap_or("0").trim().parse().ok()?;
    let patch = it.next().unwrap_or("0").trim().parse().ok()?;
    Some((major, minor, patch))
}

/// True when `candidate` is **newer** than `base`. If either side fails to parse, false (the safe side).
pub(crate) fn version_is_newer(candidate: &str, base: &str) -> bool {
    match (parse_version(candidate), parse_version(base)) {
        (Some(c), Some(b)) => c > b,
        _ => false,
    }
}

/// An open store: config, paths and the local identity, plus **the engine that is the truth source**.
pub struct Store {
    pub config: Config,
    pub paths: Paths,
    /// This store's local identity (display name, bound_hw). Never synced.
    pub identity: Identity,
    /// Whether this open re-bound `bound_hw` because it detected a clone (the CLI warns about it).
    pub forked: bool,
    /// The store engine DB (`data_dir/store.sqlite`) that **is the truth source**. Reads and writes go
    /// straight here — ops' writes land through a transaction (`write_one` / `WriteTx`). It is opened
    /// even for a read-only open ([`Store::open_read_at`]); failing to open it fails the open itself (a
    /// store without its truth source does not exist). Swapping the file out happens outside an open
    /// `Store` ([`crate::archive`]), so a `Store` without an engine is not constructible.
    pub(crate) engine: StoreEngine,
    /// How far this open reaches ([`crate::reach::Reach`]). The default is the whole machine — the
    /// human's CLI, the GUI and library use all sit here. **Only the surface that carries the AI facet
    /// (the CLI)** narrows to the bound project via [`Store::with_reach`], after which every row leaving
    /// this store belongs to that project.
    pub(crate) reach: crate::reach::Reach,
}

impl Store {
    /// Narrow this store's reads to a single project. The surface (the CLI) derives the reach from the
    /// facet and the binding and declares it once, right after open — every piece of code that later
    /// carries the store around can then stay unaware of the reach.
    pub fn with_reach(mut self, reach: crate::reach::Reach) -> Self {
        self.reach = reach;
        self
    }

    /// How far this store reaches.
    pub fn reach(&self) -> crate::reach::Reach {
        self.reach
    }

    /// Read the folder-binding registry ([`crate::binding::Registry`]) from the store's binding table
    /// (straight out of the engine that is already open).
    pub fn bindings(&self) -> crate::binding::Registry {
        crate::overview::load_bindings(self.engine.conn())
    }

    /// Write the folder-binding registry back in a single transaction, so a save can never tear: the
    /// pairs the registry has dropped go, the pairs it has gained arrive, and a folder that is still
    /// bound keeps the row — and the id — it already had ([`crate::overview::write_bindings`]).
    pub fn save_bindings(&self, reg: &crate::binding::Registry) -> Result<()> {
        let tx = self.engine.write()?;
        crate::overview::write_bindings(&tx, reg)?;
        Ok(tx.commit()?)
    }

    /// The bindings as rows, **id included** ([`crate::binding::BoundFolder`]) — what
    /// [`Self::bindings`] drops. A surface that has to name one binding rather than list a project's
    /// folders reads this one.
    pub fn bound_folders(&self) -> Result<Vec<crate::binding::BoundFolder>> {
        crate::overview::bound_folders(self.engine.conn())
    }

    /// [`Self::bound_folders`], narrowed to the folders **one project** has. This is the set a task's
    /// place is named from (`AMB-D-648`): a task's folder is one of its own project's, which is what
    /// keeps a place from naming a folder outside the project the task lives in.
    pub fn bound_folders_of(&self, project_id: i64) -> Result<Vec<crate::binding::BoundFolder>> {
        Ok(self.bound_folders()?.into_iter().filter(|f| f.project_id == project_id).collect())
    }

    /// Re-point one binding at another folder, keeping its id
    /// ([`crate::overview::repoint_binding`] carries the whole of what that means). `None` when no
    /// binding has that id.
    pub fn repoint_binding(
        &self,
        id: i64,
        project_id: i64,
        dir: &str,
    ) -> Result<Option<crate::binding::Repoint>> {
        let tx = self.engine.write()?;
        let done = crate::overview::repoint_binding(&tx, id, project_id, dir)?;
        tx.commit()?;
        Ok(done)
    }

    // ── Machine-local overview state (read receipts, inbox archive) ────────────────
    //
    // Device state that is never synced, keyed by task_id (a task's primary key). Read and written
    // straight through the engine that is already open — we never open a second connection to the same
    // file.

    /// This machine's read state (per-task last_seen plus a last_seen for the mailbox as a whole).
    pub fn read_receipts(&self) -> Result<crate::read_receipts::ReadReceipts> {
        crate::overview::read_receipts(&self.engine)
    }

    /// Mark a task as seen (last viewed at `at`).
    pub fn mark_task_seen(&self, task_id: i64, at: &str) -> Result<()> {
        crate::overview::mark_task_seen(&self.engine, task_id, at)
    }

    /// Mark the whole mailbox as seen (advance the badge's freshness baseline to `at`).
    pub fn mark_mailbox_seen(&self, at: &str) -> Result<()> {
        crate::overview::mark_mailbox_seen(&self.engine, at)
    }

    // ── Carrying a write out (mounting the outbox drive at the write seam) ─────────
    //
    // The ops write points appended semantic events to the outbox inside their transactions
    // (`AMB-D-367`); these are the mount that walks them. The cursor is owned by the walk, and both faces
    // share the one persisted cursor (`AMB-D-380`; see `crate::outbox_drive`). What the walk saw is handed
    // to the notifications here — one walk, and whoever observes a write reads what it carried out.

    /// Carry a write out once from the **persisted** cursor — the mount both faces use (`AMB-D-380`).
    ///
    /// Walks everything committed since the stored cursor, words what the projects report out of it, and
    /// persists where it got to so the next drive — in either face — continues past it. `face` is recorded
    /// beside the cursor for diagnosis. `notify_argv` is how **this face** re-runs itself as a notification
    /// sender (`AMB-D-885`) — the face owns the spelling of its own entry point, and this hands it the
    /// store to post through; there is nothing in the return to wait for. The cursor is already stored on
    /// return, and a retention gap lands in this machine's delivery log (`AMB-D-361`) — the store knows
    /// where that file is, so no face has to name it.
    pub fn drive_delivery(
        &self,
        face: crate::outbox_drive::Face,
        notify_argv: &[&str],
    ) -> Result<crate::outbox_drive::Walked> {
        let walked = self.walk_once(face)?;
        self.hand_notifications_over(&walked.seen, notify_argv);
        Ok(walked)
    }

    /// Drive **only if a previous run left the carrying unfinished** — the startup kick both faces make
    /// (`AMB-D-399`).
    ///
    /// Same walk, same cursor, same entry point as the write seam above; what differs is when it is worth
    /// making. A face reaches this on every start, reads included, so it asks first — one read — and
    /// returns `None` when the outbox was empty, taking no write lock at all. `Some` carries what the drive
    /// moved, exactly as the write seam's does.
    pub fn resume_delivery(
        &self,
        face: crate::outbox_drive::Face,
        notify_argv: &[&str],
    ) -> Result<Option<crate::outbox_drive::Walked>> {
        if !crate::outbox_drive::outbox_unfinished(&self.engine)? {
            return Ok(None);
        }
        self.drive_delivery(face, notify_argv).map(Some)
    }

    /// Drive and post **in this process** — the flush a caller asks for on purpose (`AMB-T-2470`).
    ///
    /// Same cursor and same walk as the two mounts above; what differs is that no sender process is
    /// started, so this returns only once the messages have actually been posted. There is no
    /// `notify_argv` for that reason: nothing re-runs this executable, so no face has to name its own
    /// entry point. The walk runs unconditionally rather than only when something was left standing
    /// ([`Self::resume_delivery`]): a caller asking for a flush is not asking whether one is due.
    pub fn flush_delivery(
        &self,
        face: crate::outbox_drive::Face,
    ) -> Result<crate::outbox_drive::Walked> {
        let walked = self.walk_once(face)?;
        // The flush is the one mount that does the work rather than starting it, so the notifications go
        // out here too — a caller asking for a flush is asking for it to have happened, and a process
        // started behind its back would leave it saying so before it had.
        self.post_notifications(&walked.seen);
        Ok(walked)
    }

    /// The walk the three mounts share: one pass from the persisted cursor, with nobody observing a row as
    /// it goes by. What the walk saw is [`Walked::seen`](crate::outbox_drive::Walked::seen), and each mount
    /// decides what to do with it once the transaction has closed.
    fn walk_once(
        &self,
        face: crate::outbox_drive::Face,
    ) -> Result<crate::outbox_drive::Walked> {
        crate::outbox_drive::walk_persisted(
            &self.engine,
            Some(&self.paths.delivery_log_file()),
            face,
            |_, _, _| Ok(()),
        )
    }

    /// Word what a drive walked and hand it to a sender **process** — the ride-along mounts' half
    /// (`AMB-D-885`, `AMB-D-352`).
    ///
    /// Nothing here fails the drive. A notification is worth telling and is not worth a write refusing over,
    /// so a store that will not answer and a process that will not start are both a line in the log and no
    /// more — which is the same terms an observation hook is on.
    fn hand_notifications_over(&self, seen: &[crate::notify_dispatch::Happened], notify_argv: &[&str]) {
        if seen.is_empty() || notify_argv.is_empty() {
            return;
        }
        let messages = match crate::notify_dispatch::messages(self, seen) {
            Ok(messages) if messages.is_empty() => return,
            Ok(messages) => messages,
            Err(e) => {
                tracing::warn!(error = %e, "notifications are not sent: the settings would not be read");
                return;
            }
        };
        let dispatcher = crate::notify_dispatch::SelfDispatcher::new(
            notify_argv,
            self.paths.base_dir.clone(),
        );
        use crate::notify_dispatch::Dispatcher as _;
        if let Err(e) = dispatcher.hand_over(&messages) {
            tracing::warn!(error = %e, "notifications are dropped: no sender started");
        }
    }

    /// Set a Viewer carrier off, for a write that has just committed (`AMB-D-884`).
    ///
    /// **The network is never on the write's path**, so this starts a process and returns: what the carrier
    /// is to carry is in the store, and whoever was typing waits on no server somewhere else
    /// ([`crate::viewer::send::Carrier`]).
    ///
    /// **A device with no Viewer set up starts nothing.** That is nearly every device, and the question is
    /// one secret read — far less than a process that would open the store only to find there is nowhere to
    /// send.
    ///
    /// **A carrier already carrying means none is started** ([`crate::viewer::lock::is_taken`]). A burst
    /// of commands set one process off per command, each only to find the turn taken and stop. The one
    /// that holds the turn reads the version again once it lets go and goes round for what landed under it
    /// ([`crate::viewer::send::carry_process`]), so a write that starts nothing here is still carried. A
    /// hold that cannot be asked about starts one anyway: the carrier meets the same fault and writes it
    /// into `logs/viewer-send.log`, where somebody chasing a phone that is behind will look.
    ///
    /// **It asks nothing about pacing, and it must not.** A turn is a copy-out and then a send, in that
    /// order, and only the second of the two is what a wait or a spent budget is about
    /// ([`crate::viewer::pace`]): what has moved is read out of the change feed whatever the network is
    /// doing. Stopping this on a quiet window would leave the copying undone for as long as the window
    /// lasted — and the feed waits for a carrier that is reading only until what it has not read outgrows
    /// the whole store, so a cursor left behind that is answered with a gap and paid for by copying the
    /// whole store out again. So the pause belongs where the sending is and stays there.
    ///
    /// Nothing here fails the write: it has already committed, and a carrier that did not start costs the
    /// turn and no records — what has moved is still ahead of the cursor for the next one.
    pub fn set_the_viewer_off(&self, carrier_argv: &[&str]) {
        if carrier_argv.is_empty() {
            return;
        }
        match crate::viewer::send::Server::of_device(self) {
            Ok(None) => return,
            Ok(Some(_)) => {}
            Err(e) => {
                tracing::warn!(error = %e, "the Viewer is not carried: the device's settings would not be read");
                return;
            }
        }
        match crate::viewer::lock::is_taken(&self.paths) {
            Ok(true) => return,
            Ok(false) => {}
            Err(e) => {
                tracing::warn!(error = %e, "could not ask whether a Viewer carrier is running; starting one")
            }
        }
        let carrier = crate::viewer::send::SelfCarrier::new(carrier_argv, self.paths.base_dir.clone());
        use crate::viewer::send::Carrier as _;
        if let Err(e) = carrier.set_off() {
            tracing::warn!(error = %e, "what has moved is not carried to the Viewer: no carrier started");
        }
    }

    /// **Carry a queue nobody is coming back for** (`AMB-D-884`) — the counterpart of
    /// [`Store::set_the_viewer_off`], for the rows a carrier read out and never placed.
    ///
    /// A carrier is a process, and a process can die between the reading and the placing: a machine put to
    /// sleep, a session killed, a restart. What it leaves behind is a queue, and the only thing that starts
    /// a carrier is a write — so on a device where nobody writes again, those rows sit there. The phone goes
    /// on showing what it had, with nothing anywhere to say that it is behind.
    ///
    /// **So this is asked at every startup, reads included** — which is the whole point, since the write
    /// that would otherwise carry them may be days away, and on a face whose life *is* a startup it is the
    /// only moment there is.
    ///
    /// **That is also why it asks more than the write path does.** A carrier set off by a write has a
    /// reason to run: something moved. This one's only reason is that rows are stuck, so it establishes
    /// they are stuck rather than merely waiting on purpose before it starts anything — which is
    /// [`crate::viewer::pace::stuck`]'s to answer, and this reads the three values it is answered from.
    ///
    /// They are read in the order they are cheap in. The count comes first and alone: the queue is empty
    /// on every device nobody has set the Viewer up on, so a command there stops at one count and reads
    /// nothing else.
    ///
    /// **Standing down on a wait is safe here and would not be on the write's path**, which is the whole
    /// reason the two paths differ. What a carrier does first is copy the feed out, and that has to keep
    /// up with the feed whether the sending can go or not; but the feed only moves when somebody writes,
    /// and every write either sets a carrier off or leaves it to the one carrying, which goes round again
    /// for it ([`Store::set_the_viewer_off`]). So a startup that stands down stands down on a backlog
    /// nothing is adding to.
    ///
    /// **And it leaves a pause between the carriers it starts** ([`crate::viewer::pace::started_lately`]).
    /// Nothing a read does changes what makes a queue stuck, so without the pause every command typed while
    /// the turn is free starts one more. The write path is not held to it, for the same reason it asks
    /// nothing about pacing.
    pub fn carry_what_was_left_behind(&self, carrier_argv: &[&str]) {
        if carrier_argv.is_empty() {
            return;
        }
        // The count first, and on its own: it is the cheapest question and the commonest no, so a command
        // on a device that has never touched the Viewer stops here and reads nothing else.
        let waiting = match self.viewer_waiting() {
            Ok(0) => return,
            Ok(waiting) => waiting,
            Err(e) => {
                tracing::warn!(error = %e, "what the Viewer left behind is not carried: the queue would not be read");
                return;
            }
        };
        let carrying = match self.viewer_switched_on() {
            Ok(carrying) => carrying,
            Err(e) => {
                tracing::warn!(error = %e, "what the Viewer left behind is not carried: the switch would not be read");
                return;
            }
        };
        let left = match self.viewer_carried() {
            Ok(left) => left,
            Err(e) => {
                tracing::warn!(error = %e, "what the Viewer left behind is not carried: the carrier's row would not be read");
                return;
            }
        };
        let now = chrono::Utc::now();
        if !crate::viewer::pace::stuck(waiting, carrying, &left, now) {
            return;
        }
        // Stuck stays stuck from one command to the next, so a command a second would start a carrier a
        // second. The mark is written before the start, so a command right behind this one finds it.
        if crate::viewer::pace::started_lately(crate::viewer::pace::last_startup_carrier(&self.paths), now) {
            return;
        }
        if let Err(e) = crate::viewer::pace::mark_startup_carrier(&self.paths, now) {
            tracing::warn!(error = %e, "could not write down when a startup set the Viewer carrier off; starting one");
        }
        self.set_the_viewer_off(carrier_argv);
    }

    /// The same, posted **here** rather than handed to a process — the flush's half, and the sender
    /// process's own door ([`crate::notify_dispatch::deliver`]).
    ///
    /// What refused is recorded and dropped (`AMB-D-352`). Answering with it would put a caller in the
    /// position of retrying, which is exactly what a notification is not worth.
    pub fn post_notifications(&self, seen: &[crate::notify_dispatch::Happened]) {
        if seen.is_empty() {
            return;
        }
        match crate::notify_dispatch::messages(self, seen) {
            Ok(messages) => self.send_notifications(&messages),
            Err(e) => {
                tracing::warn!(error = %e, "notifications are not sent: the settings would not be read");
            }
        }
    }

    /// Post messages already worded — what the sender process was started to do.
    ///
    /// **What refused goes into the execution log** (`AMB-D-361`). A sender is a detached process with no
    /// stdio and nobody waiting on it, so a line there is the only trace a person chasing "why did nothing
    /// arrive" can find.
    pub fn send_notifications(&self, messages: &[crate::notify_dispatch::Message]) {
        let log = self.paths.delivery_log_file();
        for (target, why) in crate::notify_dispatch::deliver(self, messages) {
            crate::delivery_log::record_refused(&log, &format!("notification target {target}: {why}"));
            tracing::warn!(target, why, "a notification was refused and is dropped");
        }
    }

    /// The inbox items archived (dismissed) on this machine, as task_ids.
    pub fn inbox_archive_ids(&self) -> Result<Vec<i64>> {
        crate::overview::inbox_archive_ids(&self.engine)
    }

    /// Archive an inbox item (idempotent).
    pub fn inbox_archive_add(&self, task_id: i64) -> Result<()> {
        crate::overview::inbox_archive_add(&self.engine, task_id)
    }

    /// Un-archive an inbox item (idempotent).
    pub fn inbox_archive_remove(&self, task_id: i64) -> Result<()> {
        crate::overview::inbox_archive_remove(&self.engine, task_id)
    }

    /// GC read receipts: drop the rows whose task_id `keep` rejects (i.e. deleted tasks). `true` if
    /// anything was dropped.
    pub fn retain_live_read_receipts(&self, keep: impl Fn(i64) -> bool) -> Result<bool> {
        crate::overview::retain_live_read_receipts(&self.engine, keep)
    }

    /// GC the inbox archive (the counterpart of [`Store::retain_live_read_receipts`]).
    pub fn retain_live_inbox_archive(&self, keep: impl Fn(i64) -> bool) -> Result<bool> {
        crate::overview::retain_live_inbox_archive(&self.engine, keep)
    }

    /// The inbox items this device has already raised an OS notification for, as task_ids.
    pub fn mailbox_notified_ids(&self) -> Result<Vec<i64>> {
        crate::overview::mailbox_notified_ids(&self.engine)
    }

    /// Record that these inbox items have now been notified (idempotent, batched).
    pub fn mailbox_notified_add(&self, task_ids: &[i64]) -> Result<()> {
        crate::overview::mailbox_notified_add(&self.engine, task_ids)
    }

    /// GC the mailbox notified set (the counterpart of [`Store::retain_live_inbox_archive`]).
    pub fn retain_live_mailbox_notified(&self, keep: impl Fn(i64) -> bool) -> Result<bool> {
        crate::overview::retain_live_mailbox_notified(&self.engine, keep)
    }

    /// The nudges to put to the person now ([`crate::nudge`]). `stage_open` answers whether a nudge's
    /// declared stage is one this caller is in — the caller holds the settings a stage is about.
    pub fn pending_nudges(
        &self,
        stage_open: impl Fn(&str) -> bool,
    ) -> Result<Vec<&'static crate::nudge::Nudge>> {
        crate::nudge::pending(&self.engine, stage_open)
    }

    /// Record that a nudge has been put — called once it has actually been shown, not when it was
    /// judged due.
    pub fn mark_nudge_put(&self, nudge_id: &str) -> Result<()> {
        crate::nudge::mark_put(&self.engine, nudge_id)
    }

    /// Where the Viewer's carrier was left ([`crate::viewer::carried`]) — this device's, one row. A
    /// store nothing has been sent from answers the default, which is the state a first run is in.
    pub fn viewer_carried(&self) -> Result<crate::viewer::carried::Carried> {
        crate::viewer::carried::read(&self.engine)
    }

    /// Write where the carrier was left. The whole row goes at once: these numbers mean nothing apart.
    pub fn set_viewer_carried(&self, left: &crate::viewer::carried::Carried) -> Result<()> {
        crate::viewer::carried::write(&self.engine, left)
    }

    /// Throw away what the carrier was holding — the numbers and the queue — so the next turn places the
    /// whole backlog again. What setup runs, under the sending turn, when the server it stands up is not
    /// the one this store already sent to.
    pub fn forget_viewer_carried(&self) -> Result<()> {
        crate::viewer::carried::forget(&self.engine)
    }

    /// What this surface still owes the person about the plugins becoming part of Amenbo, or `None`
    /// when there is nothing to say ([`crate::handover`]).
    pub fn handover_waiting(&self, surface: &str) -> Result<Option<crate::handover::Handover>> {
        crate::handover::waiting(&self.engine, surface)
    }

    /// Write down that this surface has said it. The other surface's turn is still owed.
    pub fn handover_told(&self, surface: &str) -> Result<()> {
        crate::handover::mark_told(&self.engine, surface)
    }

    /// Whether this device carries to the Viewer at all ([`crate::viewer::carried::switched_on`]). A
    /// device that has never touched the switch answers yes: standing a server up is the act of asking
    /// for this.
    pub fn viewer_switched_on(&self) -> Result<bool> {
        crate::viewer::carried::switched_on(&self.engine)
    }

    /// Throw that switch. Off, neither the reading nor the placing happens; the queue keeps either way.
    pub fn set_viewer_switched_on(&self, sending: bool) -> Result<()> {
        crate::viewer::carried::set_switched_on(&self.engine, sending)
    }

    /// How many records have been read out for the Viewer and have not landed yet.
    pub fn viewer_waiting(&self) -> Result<i64> {
        crate::viewer::carried::waiting(&self.engine)
    }

    /// Put records at the back of that queue, in the order they were read out, taking off what already
    /// waited under the same key.
    pub fn enqueue_viewer(&self, records: &[crate::viewer::carried::Waiting]) -> Result<()> {
        crate::viewer::carried::enqueue(&self.engine, records)
    }

    /// Take every version off that queue that a newer one of the same key waits behind.
    pub fn fold_viewer(&self) -> Result<()> {
        crate::viewer::carried::fold(&self.engine)
    }

    /// Take off that queue every record of a table the Viewer is not sent.
    pub fn drop_viewer_withheld(&self) -> Result<()> {
        crate::viewer::carried::drop_withheld(&self.engine)
    }

    /// The first `how_many` records waiting, oldest first — what one turn takes.
    pub fn viewer_front(
        &self,
        how_many: i64,
    ) -> Result<Vec<crate::viewer::carried::Waiting>> {
        crate::viewer::carried::front(&self.engine, how_many)
    }

    /// Drop the first `how_many` — what a turn does with what the server took. The queue is the mark, so
    /// this is the whole of how far a turn got.
    pub fn drop_viewer_front(&self, how_many: i64) -> Result<()> {
        crate::viewer::carried::drop_front(&self.engine, how_many)
    }

    /// The drift a repair last counted on this device ([`crate::viewer::repair`]), or `None` where none
    /// has been counted. It is what the press after it consents to.
    pub fn viewer_asked(&self) -> Result<Option<crate::viewer::repair::Asked>> {
        crate::viewer::repair::read_asked(&self.engine)
    }

    /// Write down that a count was shown, so the next press is the one that spends it.
    pub fn set_viewer_asked(&self, asked: &crate::viewer::repair::Asked) -> Result<()> {
        crate::viewer::repair::write_asked(&self.engine, asked)
    }

    /// Take that count away, so a press counts again rather than placing on the strength of a number
    /// already spent.
    pub fn forget_viewer_asked(&self) -> Result<()> {
        crate::viewer::repair::forget_asked(&self.engine)
    }

    /// What is written on this project's draft page ([`crate::memo`]).
    pub fn memo(&self, project_id: i64) -> Result<String> {
        crate::memo::memo(&self.engine, project_id)
    }

    /// Write this project's draft page. Blank erases it.
    pub fn set_memo(&self, project_id: i64, text: &str) -> Result<()> {
        crate::memo::set_memo(&self.engine, project_id, text)
    }

    /// What this device kept of the talk window's arrangement ([`crate::frames`]).
    pub fn saved_layout(&self) -> Result<Option<crate::frames::SavedLayout>> {
        crate::frames::saved_layout(&self.engine)
    }

    /// Keep the part of the talk window's arrangement that outlives the run.
    pub fn save_layout(&self, layout: &crate::frames::SavedLayout) -> Result<()> {
        crate::frames::save_layout(&self.engine, layout)
    }

    /// Count one launch of the app on this device (the tally two of the metrics are read from).
    pub fn record_launch(&self) -> Result<()> {
        crate::nudge::record_launch(&self.engine)
    }

    /// Whether the tick's banner has a question to put on this device today
    /// ([`crate::tick::banner_shows`]) — the whole of what the app asks before drawing it.
    pub fn tick_banner_shows(&self, today: chrono::NaiveDate) -> Result<bool> {
        crate::tick::banner_shows(self, today)
    }

    /// Put the tick's banner off until tomorrow — what the **later** button records, and the only thing
    /// it records (the question stays unanswered).
    pub fn defer_tick_banner(&self, day: &str) -> Result<()> {
        crate::overview::defer_tick_banner(&self.engine, day)
    }

    /// Has this project been opted out of the lint hooks — did `hooks uninstall` run in it
    /// ([`crate::hooks`])? It says what was explicitly asked for here, never what `.git/hooks` currently
    /// holds. The *answer* to the hook question is not per project and does not live here: it is
    /// [`crate::config::Config::hook_consent`].
    pub fn hook_opted_out(&self, project_id: i64) -> Result<bool> {
        crate::overview::hook_opted_out(&self.engine, project_id)
    }

    /// Opt a project out of the lint hooks, or take that back — what `hooks uninstall` and `hooks
    /// install` record about the repository they ran in.
    pub fn set_hook_optout(&self, project_id: i64, opted_out: bool) -> Result<()> {
        crate::overview::set_hook_optout(&self.engine, project_id, opted_out)
    }

    /// What this project answered about having its folder start an AI on `amenbo agent`
    /// ([`crate::harness`]), or `None` when it has never been asked. It says what was answered, never
    /// what the provider settings hold — those are read every time, and the two meet in
    /// [`crate::harness::reconcile`].
    pub fn harness_consent(&self, project_id: i64) -> Result<Option<crate::harness::Consent>> {
        crate::overview::harness_consent(&self.engine, project_id)
    }

    /// Record this project's answer to that question.
    pub fn set_harness_consent(
        &self,
        project_id: i64,
        consent: crate::harness::Consent,
    ) -> Result<()> {
        crate::overview::set_harness_consent(&self.engine, project_id, consent)
    }

    /// Forget this project's answer, back to never having been asked — the way a refusal is taken back,
    /// since a `no` is otherwise silent for good. The next surface that reads it puts the question again.
    pub fn clear_harness_consent(&self, project_id: i64) -> Result<()> {
        crate::overview::clear_harness_consent(&self.engine, project_id)
    }
}

/// The read-only check that makes cleaning up phantom empty stores (`doctor --fix`) safe. It reads the
/// given store engine DB (`store.sqlite`) **without `Store::open`** — so no locks and no self-healing
/// (identity backfill and friends) — and returns `true` only if it holds none of the user's content (no
/// project, no task). Any content means `false`: this may be real data rather than a phantom, and must
/// never be deleted. A missing file has no content either, so `true` (this is a read; it creates
/// nothing). The truth source is plaintext SQLite, so a legacy encrypted store makes the plaintext query
/// fail and we return `Err` — which lands the caller (`doctor --fix`) on the safe side: it cannot verify
/// the contents, so it leaves the store alone rather than deleting real data it merely cannot read. A
/// schema too old to query `project` / `task` behaves the same way. The engine is opened with
/// [`StoreEngine::open_read`], which **runs no DDL** — this is a peek at *another* store (a deletion
/// candidate), and it takes no exclusion. Content is probed with existence queries on `project` / `task`
/// directly; nothing is hydrated.
pub fn store_file_is_content_empty(path: &Path) -> Result<bool> {
    if !path.exists() {
        return Ok(true);
    }
    // Pass the version gate before opening the engine. A store past our supported ceiling errors out
    // here, which again lands `doctor --fix` on the safe side: it cannot verify the contents, so it does
    // not delete.
    open::ensure_format_supported(&crate::store_engine::probe_format_stamp(path))?;
    let engine = StoreEngine::open_read(path)?;
    // "Has content" = at least one project or task row. Tables are named from the registry and the
    // predicate reads the column straight off it. This read happens after the engine is open, so unlike
    // the probes that read the physical schema raw (`store_engine::probe_live_projects`) it may be
    // written against the registry's current shape.
    const P: col::project::Cols = col::project::ALL;
    const T: col::task::Cols = col::task::ALL;
    let mut sel = Select::new();
    let has_content = sel.pred(Exists::over(P.table).pred().or(Exists::over(T.table).pred()));
    let sql = Sql::select(&sel);
    let content = engine
        .conn()
        .query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| has_content.get(r))
        .map_err(crate::store_engine::StoreEngineError::from)?;
    Ok(!content)
}

/// Write to a temp file and rename it into place, so an interrupted write cannot leave a corrupt file.
/// This is the one atomic-write path shared by store persistence (`persist`) and the standalone
/// [`crate::config::Config::save`] that runs without an open store (first-run GUI setup, the facet
/// setters) — it is what keeps config on the filesystem without exposing it to torn writes.
pub(crate) fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, contents)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

fn ensure_dir(dir: &Path) -> Result<()> {
    if !dir.exists() {
        fs::create_dir_all(dir)?;
    }
    Ok(())
}
