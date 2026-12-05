//! The store's **version chain**.
//!
//! A store carries one monotonic integer — its format version, stamped in `store_meta`
//! ([`super::META_FORMAT_VERSION`], missing = v0). This module is the chain that moves it: a list of
//! numbered [`Step`]s, each of which takes a store from the version below it to its own, applied
//! forward from whatever the store carries. Nothing else may advance the version.
//!
//! **This is a history, not a diff.** A declarative diff — presence-guarded "drop the column if it is
//! there" calls replayed on every open — can align *structure* but cannot carry *meaning*: it cannot
//! tell a rename from a drop-and-add, or a split of one column into two, so data quietly disappears.
//! Once strangers upgrade from versions we do not know in advance, only the history survives.
//!
//! **A step is not necessarily SQL.** The truth source is one SQLite file, but a store is more than
//! that file: attachment blobs are files under the store directory, and the physical layout itself can
//! change. So a step is given both the transaction and the
//! store directory ([`Ctx`]) and may do either. Most will be one [`Apply::Sql`] batch.
//!
//! **Each step is one transaction, and the version is stamped inside it** — so a step and the version
//! that says it ran commit together, and an interrupted chain resumes at the step that did not finish.
//! The DB half of a step is therefore all-or-nothing; the file half is not (a rename is not
//! transactional), which is why the whole run is wrapped in a pre-migration backup — the one restore
//! path when a run fails.
//!
//! **Downgrades do not exist.** A store stamped above [`LATEST_VERSION`] has nothing pending here
//! ([`pending`] returns nothing); refusing to open it by name is the gate's job.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::ControlFlow;
use std::path::Path;

use rusqlite::{OptionalExtension, Transaction};

use super::{Result, StoreEngine, META_FORMAT_VERSION, META_FORMAT_VERSION_SET_BY};
use crate::progress::{Phase, Progress};

/// The version of every store this build can open — the floor the chain starts from. A store below it
/// reads as v0 and is refused by name at open, not translated.
pub const BASELINE_VERSION: i64 = 2;

/// One numbered step of the chain: it brings a store **to** version [`to`](Step::to), from the version
/// below it.
pub struct Step {
    /// The version a store carries once this step has committed. Strictly greater than the previous
    /// step's, and greater than [`BASELINE_VERSION`].
    pub to: i64,
    /// What it does, for the log and for whoever reads the chain later.
    pub name: &'static str,
    pub apply: Apply,
}

/// How a step is applied. Two shapes, one concept ("a step of the store's migration") — the store is a
/// SQLite file *and* the directory around it.
pub enum Apply {
    /// SQL run inside the step's transaction (`execute_batch`, so several statements are fine).
    ///
    /// **Raw on purpose**, and the one place the typed layer must not reach: a step is *frozen* at
    /// the meaning it had when it was written. Built from the registry, it would follow the registry —
    /// rename a column tomorrow and a step that ran on stores years ago would silently start saying
    /// something else, which is the one thing a migration chain may never do. A step names the columns the
    /// store had **then**, in text, and stays wrong-proof by never moving.
    Sql(&'static str),
    /// Anything the chain cannot say in SQL: blobs on disk, the layout of the store directory. Gets the
    /// same transaction, so the DB half of a mixed step still commits with the version stamp.
    Custom(fn(&Ctx<'_>) -> Result<()>),
}

/// What a step is allowed to touch.
pub struct Ctx<'a> {
    /// The step's transaction — commits with the version stamp, or not at all.
    pub tx: &'a Transaction<'a>,
    /// The store directory: the truth-source file's home, and the home of everything beside it
    /// (attachment blobs, the activity ledger). A file a step moves here is **not** rolled back by
    /// `tx` — that is what the pre-migration backup is for.
    pub base_dir: &'a Path,
}

/// The chain. A change that moves a store appends a step here — and that alone bumps
/// [`LATEST_VERSION`], and with it [`crate::model::FORMAT_VERSION`].
pub const STEPS: &[Step] = &[
    Step {
        to: 3,
        name: "drop the orphaned owner_account meta row",
        // `owner_account` is a store-wide scalar the retired account dimension left behind: stores born
        // before it was dropped still carry the row, and nothing names it.
        apply: Apply::Sql("DELETE FROM store_meta WHERE key = 'owner_account';"),
    },
    Step {
        to: 4,
        name: "fold the per-project hook consent into one device answer, keeping each refusal as an opt-out",
        apply: Apply::Custom(fold_hook_consent_to_device),
    },
    Step {
        to: 5,
        name: "add decision.status_changed_at, seeded from when each decision was last settled",
        // The column the reopen axis compares against (`AMB-D-373`): when a decision's status last changed.
        // Existing rows have no such instant recorded, so they are seeded once — `decided_at` for one that
        // was settled, its creation for one still under discussion. A seed taken from a record column is
        // sound precisely because it is taken *once*: from here on the intent column is what moves, and what
        // `created_at` does afterwards no longer reaches the judgement (`AMB-D-372`).
        //
        // What the seed cannot recover: a reopen that happened before this ran left no dated trace (the
        // activity log is not a system of record), so such a decision is seeded at its creation and reads as
        // "unchanged since", i.e. no warn. Erring quiet on history we cannot date is the safe side.
        //
        // `NULLIF` guards the `''` a half-written row's required-text column carries: the column's `CHECK`
        // admits an instant or NULL, and `''` is neither. The declaration is spelled out here in frozen
        // text, as every step's is — the registry may rename or reshape the column tomorrow; what this step
        // added must keep meaning what it meant.
        apply: Apply::Sql(
            "ALTER TABLE decision ADD COLUMN status_changed_at TEXT \
                 CHECK(status_changed_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z');
             UPDATE decision SET status_changed_at = COALESCE(NULLIF(decided_at, ''), NULLIF(created_at, ''));",
        ),
    },
    Step {
        to: 6,
        name: "give task.status_changed_at to a store that never got it",
        // The task-side twin of v5, arriving late: the column was declared in the registry (`AMB-D-366`'s
        // data floor) without a step to carry it, so a store any earlier build wrote has never had it and
        // would fail at the first read of a task with `no such column`. This is that step.
        //
        // **Unseeded, on purpose.** There is no honest instant to put in it. A task's creation is not when
        // its current status began, and dating every old task there would say "reserved at creation" — so
        // every premise the backlog has gathered since would read as *added after the reservation* and warn,
        // on the whole backlog at once. `NULL` is what the column already means for a row that predates it
        // (`Task::status_changed_at`), and the judgement skips a task that carries it rather than guessing.
        // The clock starts for real at that task's next status change.
        apply: Apply::Custom(add_task_status_clock),
    },
    Step {
        to: 7,
        name: "add the premise edges' intent columns, seeded from when each row was written",
        // `AMB-D-372`: the premise-change judgement dates a blocker edge and a decision link by an intent
        // column, not by `created_at`. Both columns are new, so every existing row is seeded once — from
        // `created_at`, which on these rows *is* the instant the edge was drawn (both tables are
        // insert-and-hard-delete only, with no UPDATE path to have moved it since). Taking a record column
        // as a seed is sound precisely because it is taken once: from here on the intent column is what the
        // judgement reads, and what `created_at` does afterwards no longer reaches it.
        //
        // `NULLIF` guards the `''` a row caught mid-create carries: the column's `CHECK` admits an instant
        // or NULL, and `''` is neither. Spelled in frozen text, as every step's is.
        apply: Apply::Sql(
            "ALTER TABLE task_dependency ADD COLUMN established_at TEXT \
                 CHECK(established_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z');
             ALTER TABLE decision_task_link ADD COLUMN linked_at TEXT \
                 CHECK(linked_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z');
             UPDATE task_dependency SET established_at = NULLIF(created_at, '');
             UPDATE decision_task_link SET linked_at = NULLIF(created_at, '');",
        ),
    },
    Step {
        to: 8,
        name: "add the decision edge's intent column, seeded from when each row was written",
        // The third premise edge, arriving after its two siblings (v7): a supersession had no instant to be
        // dated by, so a premise that lost currency under a holder could not be surfaced (`AMB-D-373`). The
        // seed is `created_at` for the same reason as v7's — an edge row is written once, and the one
        // rewrite it does admit (a pair's kind promoted in place) moves `updated_at`, which would date the
        // *promotion* rather than the edge. On a store this runs on the two are the same instant for every
        // row that was never promoted, and for one that was, the honest reading of a column that did not
        // exist yet is "drawn no later than this" — the quiet side, as v6's unseeded column is.
        //
        // `NULLIF` guards the `''` a row caught mid-create carries: the column's `CHECK` admits an instant
        // or NULL, and `''` is neither. Spelled in frozen text, as every step's is.
        apply: Apply::Sql(
            "ALTER TABLE decision_edge ADD COLUMN drawn_at TEXT \
                 CHECK(drawn_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z');
             UPDATE decision_edge SET drawn_at = NULLIF(created_at, '');",
        ),
    },
    Step {
        to: 9,
        name: "let task.status admit 'rejected', the terminal for work decided against",
        // `AMB-D-397`: a task nobody is going to do gets a terminal of its own, so the closed set the
        // column's `CHECK` names has to grow by one. Widening a `CHECK` is the one schema change SQLite has
        // no `ALTER TABLE` for, and the rebuild-and-swap its documentation prescribes cannot be done from
        // here — see the function.
        apply: Apply::Custom(admit_rejected_task_status),
    },
    Step {
        to: 10,
        name: "hold the concept rows to RESTRICT, so no delete of theirs happens outside a delete op",
        // `AMB-D-403`: a row that stands for a concept is deleted by an op or not at all, and `RESTRICT` is
        // how the database holds that. The ops already take their children row by row (`AMB-T-2195`), so on
        // a store that has been driven by this build nothing changes — what changes is that leaving one
        // behind now stops the parent's `DELETE` instead of sweeping it.
        apply: Apply::Custom(restrict_the_concept_references),
    },
    Step {
        to: 11,
        name: "add plugin_outbox.project, the project an event is stamped with when it is appended",
        // `AMB-D-405`: the fan-out stopped reading the project back off the record and reads it off the
        // event instead, so the outbox grew a column. A store already on disk has the table (the outbox
        // predates this), and `CREATE TABLE IF NOT EXISTS` leaves a table that is present alone — without
        // this step the first drain fails with `no such column`.
        //
        // **Unseeded, on purpose.** The rows an old store carries are events already appended, and the
        // project they belong to is exactly what was never written down; reading it back off the record
        // now is the guess this decision removed (the record may have moved, or be gone). `NULL` is the
        // column's own word for "in no project, or unknown", which is what these rows are. The window is
        // short in any case — the outbox is trimmed as soon as the fan-out has copied a row.
        apply: Apply::Custom(add_outbox_project),
    },
    Step {
        to: 12,
        name: "add plugin_queue.project, so a queued row carries the project it was fanned out for",
        // `AMB-D-405`, the other half: the runner resolves the subscription a second time, and it can only
        // answer a project-scoped plugin's gate with the project the event happened in. The fan-out has it
        // (v11 put it on the outbox row) and now copies it forward, so nothing between the queue and the
        // run reads the record back — which is the whole point on the row that has none left.
        //
        // **Unseeded, like v11's.** A row already on a queue was fanned out before anything wrote the
        // project down; `NULL` is what it is, and a project-scoped subscription fires nothing for it. The
        // window is a queue's depth, not a store's age.
        apply: Apply::Custom(add_queue_project),
    },
    Step {
        to: 13,
        name: "add plugin_outbox.record and plugin_queue.record, so a deletion carries the record that is gone",
        // `AMB-D-407`: a live record is read back by name (`AMB-D-406`), so only what cannot be read is
        // carried — and that is the deleted record's own shape, captured at the append and copied onto
        // every queue it is fanned out to. Both tables in one step because they are one path: a column on
        // the outbox alone would be dropped at the fan-out, and one on the queue alone would have nothing
        // to copy.
        //
        // **Unseeded, like v11's and v12's.** The rows an old store carries describe records that are
        // already gone, and their shape is exactly what was never written down; `NULL` is what they are,
        // and a subscriber reads it as an event from a build that did not carry one.
        apply: Apply::Custom(add_gone_record),
    },
    Step {
        to: 14,
        name: "add plugin_outbox.parent and plugin_queue.parent, so a child's deletion names what it hung on",
        // `AMB-D-407`, the other half of what a deletion cannot be asked for afterwards: `record_id` names
        // the row the event is about, so a subscriber that hears only "comment 5 is gone" cannot say which
        // task it was on. Both tables again, for the reason v13 gives — the two are one path.
        //
        // **Unseeded.** The rows an old store carries describe records already gone, and what they hung on
        // is exactly what was never written down.
        apply: Apply::Custom(add_parent),
    },
    Step {
        to: 15,
        name: "move a plugin's settings and secrets out of the user area and into each project's rows",
        // A plugin is a project's, so its values are too: the machine-wide default in `config.json` and
        // the secret in `plugin-secrets.json` become a row per project in `plugin_config` /
        // `plugin_secret`, and the two user-area homes go.
        //
        // **Seeded, unlike the four steps above it** — and this is the one place a seed is not a guess. A
        // machine-wide default is, by construction, the value every project without one of its own is
        // handed at run time, so writing it as each project's row is what that sentence *meant*, not an
        // inference about it. A project holding a value of its own keeps it: the insert stands down, and
        // the closer of the two answers stands.
        //
        // A store with no project carries the values nowhere, and that is right: nothing could ever have
        // fired for them, and inventing a project to hold them would be worse than letting them go.
        apply: Apply::Custom(move_plugin_settings_into_the_store),
    },
    Step {
        to: 16,
        name: "add harness_consent, a project's answer on being asked to start its AI on Amenbo",
        // `AMB-D-440`. The genesis batch creates a table an older store is missing at open, so this DDL
        // has usually run before the chain reaches here — writing it down anyway is what makes the chain
        // say when the table arrived, rather than leaving a reader of the frozen shapes to guess.
        //
        // **Unseeded, and there is nothing it could be seeded from.** No row is the unanswered state, and
        // nobody has been asked this question yet: inventing a `yes` for every existing project would be
        // consenting on their behalf, and a `no` would silence a question never put.
        apply: Apply::Sql(
            "CREATE TABLE IF NOT EXISTS harness_consent (\
               project_id INTEGER PRIMARY KEY REFERENCES project(id) ON DELETE CASCADE NOT NULL, \
               allowed INTEGER NOT NULL, \
               asked_again INTEGER NOT NULL\
             );",
        ),
    },
    Step {
        to: 17,
        name: "fill in the word index from the text every record already holds",
        // `AMB-D-450`. The genesis batch creates the copy table, its FTS5 index and the triggers between
        // them, so by the time the chain reaches here an older store has them — **empty**. Nothing has
        // been written since they appeared, and the index is only ever written by a field write, so
        // without this step every record that existed before the upgrade would be invisible to a word.
        //
        // Seeded, unlike every column-adding step above, and seeded from the records themselves rather
        // than from a guess: the index is derived, so "what it should hold" is not a judgement call —
        // it is what `search::rebuild` reads back out of the columns it copies.
        apply: Apply::Custom(fill_the_word_index),
    },
    Step {
        to: 18,
        name: "widen the word index past the bodies, onto the labels and what is attached",
        // `AMB-D-450`'s remaining faces: the names a person gave an axis and its values, and what an
        // attachment is called. They are text that was already in the store and simply had no copy, so
        // the step is the same rebuild v17 ran — driven by the face list, which is what changed.
        //
        // A rebuild rather than a top-up: the list is the truth about what belongs in the index, so
        // reading the store back through it leaves exactly what a store born today would hold, and
        // cannot drift by however many faces were added at once.
        apply: Apply::Custom(fill_the_word_index),
    },
    Step {
        to: 19,
        name: "fold the main-folder table into the set of bound folders, and drop it",
        // `AMB-D-531`. The bindings stop having a main folder: `binding_project_dir` is the whole of
        // them, so every row `binding_path` still holds has to arrive there before the table goes.
        //
        // Seeded, and the seed is not a guess: the two tables held the same fact — this folder is bound
        // to that project — and readers already took their union, so folding one into the other is what
        // that union *was*. `INSERT OR IGNORE` because a folder recorded in both is one folder, and the
        // pair is the key.
        //
        // Both tables are device-local and excluded from `export`, so nothing written out has to be
        // reconciled with this.
        //
        // `CREATE TABLE IF NOT EXISTS` ahead of the fold, as v4's does: the registry no longer declares
        // the table, so open stopped creating it, and a store that never had one then takes the same
        // path out as a store that did.
        apply: Apply::Sql(
            "CREATE TABLE IF NOT EXISTS binding_path (project_id INTEGER PRIMARY KEY, dir TEXT);
             INSERT OR IGNORE INTO binding_project_dir (project_id, dir) \
                 SELECT project_id, dir FROM binding_path WHERE dir IS NOT NULL;
             DROP TABLE binding_path;",
        ),
    },
    Step {
        to: 20,
        name: "add nudge_fired, the log of which nudges have already been put to the person here",
        // `AMB-D-542`. The genesis batch creates a table an older store is missing at open, so this DDL
        // has usually run before the chain reaches here — writing it down anyway is what makes the chain
        // say when the table arrived, as v16's does.
        //
        // **Unseeded, and there is nothing it could be seeded from.** An empty log is exactly the truth
        // about a store upgrading into this: no nudge has ever been put on it, because there was nothing
        // to put one with. Nor would a seed be harmless — a row here is a veto, so inventing one would
        // silence a nudge before it was ever shown.
        apply: Apply::Sql(
            "CREATE TABLE IF NOT EXISTS nudge_fired (\
               nudge_id TEXT PRIMARY KEY NOT NULL, \
               at TEXT NOT NULL\
             );",
        ),
    },
    Step {
        to: 21,
        name: "add task.draft, the fourth premise of ready",
        // `AMB-D-553`. Creation becomes two stages, and which stage a task is at is a premise of `ready`
        // rather than a sixth status — so it arrives as a column on `task`, not as a widened `CHECK`.
        //
        // **Seeded, and the seed is not a guess: `0` on every row.** A task that already exists was
        // written by a build that had no second stage, so its creation is finished by construction —
        // there is no half-built task anywhere in an older store to mistake for one. `NOT NULL DEFAULT 0`
        // is what writes that into every existing row, so there is nothing further to backfill.
        //
        // The column is spelled out here in frozen text, as every step's is: the registry may rename it
        // tomorrow, and what this step added must keep meaning what it meant.
        apply: Apply::Sql(
            "ALTER TABLE task ADD COLUMN draft BOOLEAN NOT NULL DEFAULT 0 CHECK(draft IN (0, 1));",
        ),
    },
    Step {
        to: 22,
        name: "add project_version, the version a project answers a sync with",
        // `AMB-D-582`. The genesis batch creates a table an older store is missing at open, so this DDL
        // has usually run before the chain reaches here — writing it down anyway is what makes the chain
        // say when the table arrived, as v20's does.
        //
        // **Unseeded, and `0` — the absent row — is the honest seed.** The version is the feed id of the
        // last transaction that touched the project, and no build before this one stamped one, so there
        // is nothing in an upgrading store to read it off. Absent reads as `0`, which sits below every id
        // the feed will hand out next: the first write after the upgrade moves the project forward, and
        // whoever carries it out sends the whole thing once. Seeding it with today's feed head would
        // instead claim the project last changed at an instant nothing about it did, and hold back the
        // send that upgrade owes.
        apply: Apply::Sql(
            "CREATE TABLE IF NOT EXISTS project_version (\
               project_id INTEGER PRIMARY KEY REFERENCES project(id) ON DELETE CASCADE NOT NULL, \
               version BIGINT NOT NULL\
             );",
        ),
    },
    Step {
        to: 23,
        name: "add change_feed.project, the window each change belongs to",
        apply: Apply::Custom(add_feed_project),
    },
    Step {
        to: 24,
        name: "let a plugin's gate, settings and secrets sit at the device layer",
        apply: Apply::Custom(open_the_plugin_layer_key),
    },
    Step {
        to: 25,
        name: "give a bound folder an id something else can point at",
        apply: Apply::Custom(key_the_bindings_by_id),
    },
    Step {
        to: 26,
        name: "add task.at_binding_id, the bound folder a task is worked in",
        // `AMB-D-648`. A task may name one of its project's bound folders, and it names it by the id v25
        // gave that row.
        //
        // **Unseeded, and NULL is the only honest seed.** The place is never inferred — not from where a
        // task was filed, not from its title, not from its classification (the decision says so in as
        // many words) — so there is nothing in an existing store to read one off. NULL is what every task
        // written before this means, and what it will go on meaning until somebody says otherwise.
        //
        // The column is spelled out here in frozen text, as every step's is, and carries no `REFERENCES`:
        // the bindings are device-local and `export` leaves them behind, so a constraint would keep a
        // task from travelling (see the registry's note on the column).
        apply: Apply::Sql("ALTER TABLE task ADD COLUMN at_binding_id BIGINT;"),
    },
    Step {
        to: 27,
        name: "add dimension.show_on_card, whether an axis belongs on the task card",
        // `AMB-D-651`. Which axes a board puts on its cards is settled by the axis itself rather than by
        // the device looking at it, so it arrives as a column on `dimension` — one flag per axis, and
        // none per value.
        //
        // **Seeded, and the seed is not a guess: `0` on every row.** The decision starts every axis on
        // the "not shown" side, the one an upgrading store's axes were already read as, so what the
        // cards drew yesterday is what they draw after this runs. `NOT NULL DEFAULT 0` writes that into
        // every existing row and there is nothing further to backfill — the same shape as v21's.
        //
        // The column is spelled out here in frozen text, as every step's is: the registry may rename it
        // tomorrow, and what this step added must keep meaning what it meant.
        apply: Apply::Sql(
            "ALTER TABLE dimension ADD COLUMN show_on_card BOOLEAN NOT NULL DEFAULT 0 \
                 CHECK(show_on_card IN (0, 1));",
        ),
    },
    Step {
        to: 28,
        name: "index the tasks that carry a due day",
        // `AMB-D-718`: the tick's banner asks, on every launch, whether anything is still owed a warning.
        // Unindexed that is one full pass over the task table per launch, heaviest on the store that
        // answers no — the person who never puts a day on anything.
        //
        // **The version is what this step is for.** `due_on` is a genesis column, so the index itself is
        // declared in `schema::EXTRA_SQL` and every open creates it, an existing store's included — a
        // partial index needs no column carried and no row rewritten. What a store cannot do for itself
        // is say which shape it is now in, and the frozen shapes are dated by this chain
        // (`super::schema_frozen`), so moving the genesis DDL is what appends a step here. The statement
        // is repeated in frozen text rather than referenced, as every step's is.
        apply: Apply::Sql(
            "CREATE INDEX IF NOT EXISTS task_by_due ON task(due_on) WHERE due_on IS NOT NULL;",
        ),
    },
    Step {
        to: 29,
        name: "add dimension.required, whether an axis refuses to be left empty",
        // `AMB-D-734`. Whether a task may finish its creation without a value on this axis is the axis's
        // own answer, so it arrives as a column on `dimension` — one flag per axis, and none per value.
        //
        // **Seeded, and the seed is not a guess: `0` on every row.** The decision starts every axis on
        // the "not required" side, which is what an upgrading store's axes were already read as, so no
        // creation that could be finished yesterday is refused after this runs. `NOT NULL DEFAULT 0`
        // writes that into every existing row and there is nothing further to backfill — the same shape
        // as v27's.
        //
        // The column is spelled out here in frozen text, as every step's is: the registry may rename it
        // tomorrow, and what this step added must keep meaning what it meant.
        apply: Apply::Sql(
            "ALTER TABLE dimension ADD COLUMN required BOOLEAN NOT NULL DEFAULT 0 \
                 CHECK(required IN (0, 1));",
        ),
    },
    Step {
        to: 30,
        name: "give a classification axis and its values a slug, unique where each is named",
        apply: Apply::Custom(slug_the_dimension_model),
    },
    Step {
        to: 31,
        name: "add decision_dimension_value, the decision's side of the classification axes",
        // `AMB-D-781`: a decision answers the same axes a task does, with the same values, so the
        // assignment arrives as a table of its own beside `task_dimension_value` rather than as a
        // polymorphic arm on it.
        //
        // **The version is what this step is for**, as v28's is. A whole table is not a column: genesis
        // is `CREATE TABLE IF NOT EXISTS` over the registry and runs at every open, so an existing store
        // grows this table on its next one, with no row to carry and nothing to backfill (there are no
        // rows yet — the decision starts every existing decision unclassified, and classifying one is a
        // deliberate act from here on). What a store cannot do for itself is say which shape it is now
        // in, and the frozen shapes are dated by this chain (`super::schema_frozen`), so moving the
        // genesis DDL is what appends a step here.
        //
        // The DDL is repeated in frozen text rather than referenced, as every step's is: the registry may
        // rename a column tomorrow, and what this step added must keep meaning what it meant.
        apply: Apply::Sql(
            "CREATE TABLE IF NOT EXISTS decision_dimension_value (\
                 id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL, \
                 decision_id BIGINT NOT NULL DEFAULT 0 REFERENCES decision(id) \
                     ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED, \
                 dimension_id BIGINT NOT NULL DEFAULT 0 REFERENCES dimension(id) \
                     ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED, \
                 value_id BIGINT NOT NULL DEFAULT 0 REFERENCES dimension_value(id) \
                     ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED, \
                 created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB \
                     '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'), \
                 updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB \
                     '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')\
             );\
             CREATE INDEX IF NOT EXISTS decision_dimension_value_by_decision \
                 ON decision_dimension_value(decision_id);",
        ),
    },
    Step {
        to: 32,
        name: "add dimension.applies_to, which of the two entities an axis classifies",
        // `AMB-D-789`. An axis is one mechanism serving tasks and decisions alike, and until this column
        // it served them both whether or not that made sense — a work-shaped axis leaked into every
        // decision pane. Which side it means anything on is the axis's own answer, so it arrives as a
        // column on `dimension`, beside `show_on_card` and `required`.
        //
        // **Seeded, and the seed is the wide side: `both` on every row.** This is where it parts from
        // v27's and v29's shape. Those two start at their column's own `DEFAULT`, so `NOT NULL DEFAULT 0`
        // was the whole backfill; here the default is the `''` every required text column carries — the
        // not-yet-written sentinel, which is not one of the three values a reader may hydrate. So the
        // column is added at the registry's own declaration (the two DDL sites must land on the same
        // table) and every existing row is then written to `both`, which is how every axis in an
        // upgrading store was already read.
        //
        // The column is spelled out here in frozen text, as every step's is: the registry may rename it
        // tomorrow, and what this step added must keep meaning what it meant.
        apply: Apply::Sql(
            "ALTER TABLE dimension ADD COLUMN applies_to TEXT NOT NULL DEFAULT '' \
                 CHECK(applies_to IN ('', 'task', 'decision', 'both'));\
             UPDATE dimension SET applies_to = 'both';",
        ),
    },
    Step {
        to: 33,
        name: "rename the dependency dataset to task_dependency in the change feed",
        // `AMB-D-807`. The registry used to carry a dataset's key and its table as two words, and
        // `task_dependency` was the only entry where they differed: the feed named it `dependency` while
        // the road that reads records back answered under `task_dependency`, so a carrier keyed the same
        // record twice and a delete never landed. Folding the two into one word is what fixes it, and the
        // rows already in the feed still carry the old key.
        //
        // **The rewrite and the switch have to land together.** A feed still saying `dependency` while
        // `sync records` no longer answers to it is the same mismatch pointed the other way, so the
        // rewrite rides in the release that folds the field — not a step of its own ahead of it.
        //
        // The feed is a 5,000-row window and would turn over on its own in a few days; those days are the
        // ones a carrier would lose the edges written in them.
        //
        // Frozen text, like every step's: the registry may rename the dataset again tomorrow, and what
        // this step rewrote must keep meaning what it meant.
        apply: Apply::Sql(
            "UPDATE change_feed SET dataset = 'task_dependency' WHERE dataset = 'dependency';",
        ),
    },
    Step {
        to: 34,
        name: "widen dimension.cardinality by one value, so an axis can admit several at once",
        apply: Apply::Custom(admit_multi_cardinality),
    },
    Step {
        to: 35,
        name: "let an axis's values be closed: widen dimension.role, and give dimension_value its flag",
        apply: Apply::Custom(let_a_value_be_closed),
    },
    Step {
        to: 36,
        name: "give the project row its icon, and the hash of the original that icon was baked from",
        // `AMB-D-839`: an image a human registers is kept twice — the small version everything displays,
        // and the original, so a different size can be baked later without asking for the file again. The
        // facet avatars keep the pair in config; a project keeps it on its own row, which is what these
        // two columns are. Both are nullable and seeded at null: no project could have had an icon before
        // this, so "has none" is the truth about every existing row, not a gap to fill in.
        //
        // The declarations are spelled out here in frozen text, as every step's are — the registry may
        // rename or reshape the columns tomorrow; what this step added must keep meaning what it meant.
        apply: Apply::Sql(
            "ALTER TABLE project ADD COLUMN icon TEXT;
             ALTER TABLE project ADD COLUMN icon_source TEXT;",
        ),
    },
    Step {
        to: 37,
        name: "add secret, where Amenbo's own features keep a credential",
        // `AMB-D-884`: mail, Slack and the Viewer become the body's own features, and the table their
        // secrets lived in (`plugin_secret`) goes with the mechanism that held them. `config.json` says of
        // itself that it holds no secrets, so this is the body's first place for one.
        //
        // **The version is what this step is for**, as v31's is. A whole table is not a column: genesis is
        // `CREATE TABLE IF NOT EXISTS` over the registry and runs at every open, so an existing store grows
        // this table on its next one, with nothing to backfill — no build before this one wrote a row that
        // belongs here, and the migration off the plugins is a program of its own rather than a step in
        // this chain. What a store cannot do for itself is say which shape it is now in, and the frozen
        // shapes are dated by this chain (`super::schema_frozen`), so moving the genesis DDL is what
        // appends a step here.
        //
        // The DDL is repeated in frozen text rather than referenced, as every step's is: the registry may
        // rename a column tomorrow, and what this step added must keep meaning what it meant.
        apply: Apply::Sql(
            "CREATE TABLE IF NOT EXISTS secret (\
                 id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL, \
                 project_id BIGINT REFERENCES project(id) \
                     ON DELETE CASCADE ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED, \
                 area TEXT NOT NULL DEFAULT '' CHECK(area IN ('', 'notify', 'viewer')), \
                 owner_id BIGINT, \
                 field_key TEXT NOT NULL DEFAULT '', \
                 value TEXT NOT NULL DEFAULT '', \
                 created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB \
                     '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'), \
                 updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB \
                     '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')\
             );\
             CREATE UNIQUE INDEX IF NOT EXISTS secret_address \
                 ON secret(project_id, area, COALESCE(owner_id, 0), field_key);\
             CREATE UNIQUE INDEX IF NOT EXISTS secret_address_device \
                 ON secret(area, COALESCE(owner_id, 0), field_key) WHERE project_id IS NULL;",
        ),
    },
    Step {
        to: 38,
        name: "add the notification tables — the device's targets, and each project's row",
        // `AMB-D-885`: mail and Slack become one feature, whose connections sit on the device under a name
        // and whose projects select from them. Four tables' worth of settings had nowhere to live: the
        // plugins kept theirs in `plugin_config`, which goes with the mechanism.
        //
        // **The version is what this step is for**, exactly as v37's is. Genesis is
        // `CREATE TABLE IF NOT EXISTS` over the registry and runs at every open, so an existing store grows
        // these tables on its next one with nothing to backfill — carrying what the plugins wrote across is
        // a program of its own, not a step in this chain. What a store cannot do for itself is say which
        // shape it is now in, and the frozen shapes are dated here (`super::schema_frozen`).
        //
        // The DDL is repeated in frozen text rather than referenced, as every step's is: the registry may
        // rename a column tomorrow, and what this step added must keep meaning what it meant.
        apply: Apply::Sql(
            "CREATE TABLE IF NOT EXISTS notify_target (\
                 id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL, \
                 kind TEXT NOT NULL DEFAULT '' CHECK(kind IN ('', 'slack', 'mail')), \
                 name TEXT NOT NULL DEFAULT '', \
                 is_default BOOLEAN NOT NULL DEFAULT 0 CHECK(is_default IN (0, 1)), \
                 smtp_host TEXT, \
                 smtp_port BIGINT, \
                 smtp_user TEXT, \
                 mail_from TEXT, \
                 created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB \
                     '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'), \
                 updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB \
                     '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')\
             );\
             CREATE TABLE IF NOT EXISTS project_notify (\
                 id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL, \
                 project_id BIGINT NOT NULL DEFAULT 0 REFERENCES project(id) \
                     ON DELETE CASCADE ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED, \
                 enabled BOOLEAN NOT NULL DEFAULT 0 CHECK(enabled IN (0, 1)), \
                 mail_to TEXT NOT NULL DEFAULT '', \
                 created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB \
                     '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'), \
                 updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB \
                     '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'), \
                 UNIQUE (project_id)\
             );\
             CREATE TABLE IF NOT EXISTS project_notify_target (\
                 id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL, \
                 project_id BIGINT NOT NULL DEFAULT 0 REFERENCES project(id) \
                     ON DELETE CASCADE ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED, \
                 target_id BIGINT NOT NULL DEFAULT 0 REFERENCES notify_target(id) \
                     ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED, \
                 created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB \
                     '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'), \
                 updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB \
                     '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'), \
                 UNIQUE (project_id, target_id)\
             );\
             CREATE TABLE IF NOT EXISTS project_notify_event (\
                 id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL, \
                 project_id BIGINT NOT NULL DEFAULT 0 REFERENCES project(id) \
                     ON DELETE CASCADE ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED, \
                 event TEXT NOT NULL DEFAULT '' CHECK(event IN ('', 'task.created', \
                     'task.status_changed', 'task.done', 'task.rejected', 'task.assigned', \
                     'task.moved', 'task.deleted', 'decision.accepted', 'decision.rejected', \
                     'comment.added', 'comment.removed', 'task.due', 'task.due_tomorrow')), \
                 created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB \
                     '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'), \
                 updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB \
                     '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'), \
                 UNIQUE (project_id, event)\
             );\
             CREATE INDEX IF NOT EXISTS project_notify_target_by_target \
                 ON project_notify_target(target_id);",
        ),
    },
    Step {
        to: 39,
        name: "add the Viewer's carrier tables — where it was left, and what it has yet to send",
        // `AMB-D-884`: the carrier that puts the backlog in the reader's own Cloudflare account becomes the
        // body's own, and what it was left holding came with it. A plugin kept that in a file beside its
        // binary; there is no such file any more, and no `plugin_config` to put it in either.
        //
        // **The version is what this step is for**, as v37's and v38's are. Genesis is
        // `CREATE TABLE IF NOT EXISTS` over the registry and runs at every open, so an existing store grows
        // these on its next one. There is nothing to backfill and nothing that could be: a carrier with no
        // memory places the whole backlog, which is what a first run does — and that is the honest state of
        // a store upgrading into this, since nothing has ever been sent from it.
        //
        // The DDL is repeated in frozen text rather than referenced, as every step's is: the registry may
        // rename a column tomorrow, and what this step added must keep meaning what it meant.
        apply: Apply::Sql(
            "CREATE TABLE IF NOT EXISTS viewer_send (\
                 id INTEGER PRIMARY KEY CHECK (id = 1) NOT NULL, \
                 version BIGINT NOT NULL, \
                 cursor BIGINT NOT NULL, \
                 placed BIGINT NOT NULL, \
                 seq BIGINT NOT NULL, \
                 quiet_until TEXT, \
                 spent BIGINT NOT NULL, \
                 spent_on TEXT, \
                 build BIGINT NOT NULL\
             );\
             CREATE TABLE IF NOT EXISTS viewer_pending (\
                 id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL, \
                 record_key TEXT NOT NULL, \
                 op TEXT CHECK(op IN ('put', 'del')) NOT NULL, \
                 body TEXT\
             );",
        ),
    },
    Step {
        to: 40,
        name: "add what the Viewer's repair last counted, so the press after it is the one that spends it",
        // `AMB-D-884` and `AMB-D-814`: comparing the server with this machine is cheap and placing the
        // difference is not, so the first press counts and the second places. The two presses are two runs
        // of a process that remembers nothing, and this row is what stands between them.
        //
        // It is a table of its own rather than three more columns on `viewer_send`: a turn reads that row,
        // sends, and writes it back, so a count landing inside one would be written over by the turn that
        // never saw it.
        //
        // **The version is what this step is for**, as v39's is. Genesis is `CREATE TABLE IF NOT EXISTS`
        // over the registry and runs at every open, so an existing store grows this on its next one. There
        // is nothing to backfill: a store upgrading into this has been shown no count, which is what an
        // absent row says.
        apply: Apply::Sql(
            "CREATE TABLE IF NOT EXISTS viewer_asked (\
                 id INTEGER PRIMARY KEY CHECK (id = 1) NOT NULL, \
                 asked_at TEXT NOT NULL, \
                 to_place BIGINT NOT NULL, \
                 to_drop BIGINT NOT NULL\
             );",
        ),
    },
    Step {
        to: 41,
        name: "add the Viewer's switch, and when it last placed anything",
        // `AMB-D-884`: the screen says whether this device is carrying and when it last did, and neither
        // was anywhere to be read. The switch is a table of its own because standing a server up throws
        // the carrier's row away — a switch that came back on because somebody pressed setup is a switch
        // nobody threw.
        //
        // **The column is added only where it is missing, and that is not belt and braces.** Genesis is
        // `CREATE TABLE IF NOT EXISTS` over today's registry and runs before this chain on every open, so
        // a store from before `viewer_send` existed at all has the table created here complete — column
        // and all — and a plain `ALTER TABLE … ADD COLUMN` would then fail on a column already there.
        // Every earlier `ADD COLUMN` step in this chain alters a table that exists in the oldest store
        // this build opens, so none of them could meet that; this is the first to alter one the chain
        // itself introduced.
        apply: Apply::Custom(add_the_viewers_switch),
    },
    Step {
        to: 42,
        name: "carry what the four official plugins held into the body, and take them away",
        apply: Apply::Custom(carry_the_official_plugins_into_the_body),
    },
    Step {
        to: 43,
        name: "drop the plugin mechanism's tables — nothing reads or writes them any more",
        // `AMB-D-884`: the mechanism is gone, and with it every reader and every writer of these five.
        // v42 above already moved what the four official plugins held into the body and emptied them, so
        // what is dropped here is either nothing or a third party's rows, which no build after this one
        // can run anything with.
        //
        // The indexes go with their tables — SQLite drops an index when the table under it goes — so
        // naming them would be naming what is already gone.
        //
        // **`plugin_outbox` stays**, name and all: the drive at the write seam walks it for the
        // notifications (`AMB-D-901`), and only its spelling is the mechanism's. v44 below is where that
        // spelling goes.
        //
        // The execution log goes here too — a file rather than a table, which is why this is not SQL.
        apply: Apply::Custom(drop_the_plugin_mechanism),
    },
    Step {
        to: 44,
        name: "rename the outbox and its three keys — the mechanism they were spelled for is gone",
        // `AMB-D-901` left the spelling where it was: the names were stored data, and the mechanism they
        // came from was still standing. `AMB-T-4770` took it away, so `plugin_outbox`,
        // `plugin_dispatch_cursor`, `plugin_dispatch_cursor_face` and `plugin_outbox_truncated_through`
        // now name a reader that does not exist. The table and the three keys are the store's, and this
        // is what moves them.
        apply: Apply::Custom(rename_the_outbox),
    },
    Step {
        to: 45,
        name: "draw each pane's id afresh as a UUID, and move the homes held under the old ones",
        // `AMB-D-897`: a counted id is only as unique as the count it came from, and that count sat
        // in the same row as the panes — so a row that would not parse took the count down with it
        // and the next run began at "1" again, onto ids a name and a way back into a session were
        // already held against (`AMB-T-4843`).
        apply: Apply::Custom(draw_the_pane_ids_afresh),
    },
    Step {
        to: 46,
        name: "add task_made_in and decision_made_in, the session a task or a decision was made in",
        // `AMB-D-897`. The genesis batch creates a table an older store is missing at open, so this DDL
        // has usually run before the chain reaches here — writing it down anyway is what makes the chain
        // say when the tables arrived, rather than leaving a reader of the frozen shapes to guess.
        //
        // **Unseeded, and there is nothing to seed them from.** What pane a task was made in was never
        // written anywhere, so every task that already exists has no row here — which is the same thing
        // a task made outside the talk window has, and reads the same way.
        apply: Apply::Sql(
            "CREATE TABLE IF NOT EXISTS task_made_in (\
               id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL, \
               task_id BIGINT NOT NULL DEFAULT 0 REFERENCES task(id) \
                 ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED, \
               pane TEXT NOT NULL DEFAULT '', \
               pane_name TEXT, \
               pane_resume TEXT, \
               created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'), \
               updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')\
             );
             CREATE UNIQUE INDEX IF NOT EXISTS task_made_in_by_task ON task_made_in(task_id);
             CREATE TABLE IF NOT EXISTS decision_made_in (\
               id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL, \
               decision_id BIGINT NOT NULL DEFAULT 0 REFERENCES decision(id) \
                 ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED, \
               pane TEXT NOT NULL DEFAULT '', \
               pane_name TEXT, \
               pane_resume TEXT, \
               created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'), \
               updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')\
             );
             CREATE UNIQUE INDEX IF NOT EXISTS decision_made_in_by_decision \
               ON decision_made_in(decision_id);",
        ),
    },
    Step {
        to: 47,
        name: "add decision.draft, the premise that says the writing is not finished",
        // `AMB-D-918`. A decision under discussion stops being a status and becomes a flag, the shape
        // `task.draft` has carried since v21 — so it arrives as a column on `decision`, not as a
        // widened `CHECK`. `status` is left exactly where it is; the step that folds `proposed` away
        // comes later.
        //
        // **Seeded, and the seed is not a guess: `0` on every row.** A decision that already exists
        // was written by a build with no second stage, so its writing is finished by construction —
        // there is no half-written decision anywhere in an older store to mistake for one.
        // `NOT NULL DEFAULT 0` is what writes that into every existing row, so there is nothing
        // further to backfill.
        apply: Apply::Sql(
            "ALTER TABLE decision ADD COLUMN draft BOOLEAN NOT NULL DEFAULT 0 CHECK(draft IN (0, 1));",
        ),
    },
    Step {
        to: 48,
        name: "fold decision.proposed away, and rename accepted to decided",
        apply: Apply::Custom(fold_the_proposal_away),
    },
    Step {
        to: 49,
        name: "put the split a project was held at onto each of that project's panes, as a size",
        // `AMB-D-939`: a pane holds an order and a size, and the pages fall out of laying them down.
        // The split was one answer for a whole project, so it is read once here and written onto the
        // panes — after which nothing in the build knows what a count was. Reading both shapes
        // instead would leave every layer to decide which one it writes in, which is the split the
        // decision is about.
        apply: Apply::Custom(lay_the_panes_out_by_size),
    },
    Step {
        to: 50,
        name: "lay the automation tables down, and let a comment and an attachment name a step of a run",
        apply: Apply::Custom(lay_the_automation_tables_down),
    },
    Step {
        to: 51,
        name: "take the queue out of automation_run.status",
        apply: Apply::Custom(take_the_run_queue_away),
    },
    Step {
        to: 52,
        name: "admit no_way_on as a reason a run stopped",
        apply: Apply::Custom(admit_the_run_with_nowhere_to_go),
    },
    Step {
        to: 53,
        name: "fold the automation definition into three layers — automation, action, step",
        apply: Apply::Custom(fold_the_automation_into_three_layers),
    },
    Step {
        to: 54,
        name: "rename automation_step to automation_action_step, after the owner it now hangs on",
        apply: Apply::Custom(name_the_step_after_its_action),
    },
    Step {
        to: 55,
        name: "join what an action declares to the step inside it",
        apply: Apply::Custom(join_the_action_to_its_step),
    },
    Step {
        to: 56,
        name: "drop automation_step_note, the last name v50 lays down that no registry has",
        // `AMB-D-949`. v50 lays `automation_step_note` down in frozen text, and v53's fold drops it
        // wherever the fold runs. The fold is skipped whole on a store born below v50 — genesis
        // handed that store today's registry, which has no such table — so there v50's name is laid
        // down over a store that never asked for it and stays, with nothing in the build that reads
        // it. `automation_step` was the other name of that pair, and v54's rename cleared it away.
        //
        // **Empty by construction, which is why the drop is the whole of the step.** No op has ever
        // known this name on that path: the registry did not carry it when the store was born, and
        // no op runs during a migration. Nothing is rewritten in `change_feed` for the same reason —
        // a dataset key that was never handed out leaves no row for a carrier to be served. It is
        // also what makes the `REFERENCES` the table still spells at `automation_step`, a name v54
        // took away, cost nothing: dropping an empty table deletes no row for a foreign key to be
        // checked against.
        apply: Apply::Sql("DROP TABLE IF EXISTS automation_step_note;"),
    },
    Step {
        to: 57,
        name: "take the preamble off an automation — the build writes it now",
        apply: Apply::Custom(take_the_preamble_off_the_definition),
    },
    Step {
        to: 58,
        name: "wire what a lone step hands on out to the action it is inside",
        apply: Apply::Custom(wire_the_step_s_outputs_out_to_the_action),
    },
    Step {
        to: 59,
        name: "drop the shared documents, and give an action a note of its own",
        apply: Apply::Custom(take_the_shared_documents_away),
    },
    Step {
        to: 60,
        name: "say how a run ended — completed, failed or canceled — instead of done or stopped",
        apply: Apply::Custom(say_how_a_run_ended),
    },
    Step {
        to: 61,
        name: "let a person say they have seen a failed run",
        apply: Apply::Custom(let_a_failure_be_acknowledged),
    },
    Step {
        to: 62,
        name: "key the ways out — lines, the run's copies and its records name a way out by its row",
        apply: Apply::Custom(key_the_ways_out),
    },
    Step {
        to: 63,
        name: "copy the wires into a run's copy of each step it can still open",
        apply: Apply::Custom(copy_the_wires_into_the_run),
    },
    Step {
        to: 64,
        name: "choose a step's agent and model where its action is placed, not on the step",
        apply: Apply::Custom(choose_the_agent_where_the_action_is_placed),
    },
    Step {
        to: 65,
        name: "key the ports — wires, the run's copies and its values name a port by its row",
        apply: Apply::Custom(key_the_ports),
    },
    Step {
        to: 66,
        name: "copy what follows each way out into a run's copies, and mark the one it starts at",
        apply: Apply::Custom(copy_the_lines_into_the_run),
    },
    Step {
        to: 67,
        name: "add the task comment's intent column, seeded from when each row was written",
        // `AMB-D-963`. A comment posted while a task is held is shown to the holder when they close it,
        // and "while held" is a comparison against the task's `status_changed_at` — which a comment had
        // no intent column to stand on (`AMB-D-372` keeps `created_at` out of it). The seed is
        // `created_at` for the reason v7's and v8's are: a comment row is written once and an edit
        // moves `updated_at` and `edited_at`, never the instant it was posted.
        //
        // `NULLIF` guards the `''` a row caught mid-create carries: the column's `CHECK` admits an instant
        // or NULL, and `''` is neither. Spelled in frozen text, as every step's is.
        apply: Apply::Sql(
            "ALTER TABLE task_comment ADD COLUMN posted_at TEXT \
                 CHECK(posted_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z');
             UPDATE task_comment SET posted_at = NULLIF(created_at, '');",
        ),
    },    Step {
        to: 68,
        name: "mark the actions, the steps and a run's copies of them that are Amenbo's own built-ins",
        // `AMB-D-964`. A built-in is a kind of step Amenbo carries out itself rather than an agent in a
        // terminal. The key is NULL on every row already written: none of them is a built-in, since
        // no build before this one had any.
        apply: Apply::Custom(mark_the_builtins),
    },
    Step {
        to: 69,
        name: "admit left_task_open as a reason a run failed",
        apply: Apply::Custom(admit_the_run_that_left_its_task_open),
    },
    Step {
        to: 70,
        name: "hand a step the task it is on, with the switch on the step and a run's copy of it",
        // `AMB-D-965`. The switch starts on, so every step already written is turned on with it.
        apply: Apply::Custom(hand_the_task_to_the_steps),
    },
    Step {
        to: 71,
        name: "record on a step execution that its report was kept off a closed task",
        // `AMB-D-963`. Off on every row already written: whether an earlier report was kept off its task
        // was never recorded, and nothing can tell now.
        apply: Apply::Custom(record_the_withheld_report),
    },
    Step {
        to: 72,
        name: "split the switch that hands a step its task into its notes, its decisions and its comments",
        // Each of the three starts where the one switch stood, so no step changes what it is handed.
        apply: Apply::Custom(split_the_task_handed_to_the_steps),
    },
    Step {
        to: 73,
        name: "call the choice that does not wait for a task to take by the way out it leaves by",
        apply: Apply::Custom(rename_the_choice_that_goes_on),
    },
    Step {
        to: 74,
        name: "give every way out a name, the unnamed one taking the done way out's",
        apply: Apply::Custom(name_the_unnamed_ways_out),
    },
    Step {
        to: 75,
        name: "give an action with steps and no entry the first of its steps as its entry",
        apply: Apply::Custom(enter_each_action_at_its_first_step),
    },
    Step {
        to: 76,
        name: "declare a way out's name NOT NULL",
        apply: Apply::Custom(hold_every_way_out_to_its_name),
    },
    Step {
        to: 77,
        name: "let a run carry what a person handed over at launch, text and files",
        apply: Apply::Custom(let_a_run_be_handed_things),
    },
    Step {
        to: 78,
        name: "name the axis a built-in that splits by one splits by",
        // `AMB-D-972`. NULL on every row already written: no build before this one carried a built-in
        // that splits by an axis.
        apply: Apply::Custom(name_the_axis_a_split_splits_by),
    },
    Step {
        to: 79,
        name: "let a run carry the title, notes and classification of the task it starts by filing",
        // `AMB-D-970`. NULL on every row already written: no run before this one was handed a task to file.
        apply: Apply::Custom(let_a_run_be_handed_a_task_to_file),
    },
    Step {
        to: 80,
        name: "take away the text a run kept from its launch, which nothing reads",
        apply: Apply::Custom(forget_the_text_a_run_was_handed),
    },
    Step {
        to: 81,
        name: "say a run and a task that can be taken in the words the screens use, in the built-ins that file and take a task",
        apply: Apply::Custom(say_run_and_ready_in_the_screens_words),
    },
    Step {
        to: 82,
        name: "say who acknowledged a failed run, a person for every mark already there",
        apply: Apply::Custom(say_who_acknowledged_a_failure),
    },
    Step {
        to: 83,
        name: "add dimension.sequential, whether a task waits for the values ordered before its own",
        // `AMB-D-990`. Whether an axis's order is the run of stages its tasks wait along is the axis's
        // own answer, so it arrives as a column on `dimension` beside `required`.
        //
        // **Seeded, and the seed is not a guess: `0` on every row.** The decision starts every axis off,
        // which is how an upgrading store's axes were already read, so no task that could be reserved
        // yesterday waits after this runs. `NOT NULL DEFAULT 0` writes that into every existing row and
        // there is nothing further to backfill — v29's shape.
        //
        // The column is spelled out here in frozen text, as every step's is: the registry may rename it
        // tomorrow, and what this step added must keep meaning what it meant.
        apply: Apply::Sql(
            "ALTER TABLE dimension ADD COLUMN sequential BOOLEAN NOT NULL DEFAULT 0 \
                 CHECK(sequential IN (0, 1));",
        ),
    },
    Step {
        to: 84,
        name: "add dimension_value.closed_changed_at, when a value was last closed or reopened",
        // `AMB-D-990`. A task under way is left alone when a value ordered before its own is reopened, so
        // its holder is shown it instead (`AMB-D-366`) — and "after the reservation" needs the reopen dated
        // by a clock of its own, since `updated_at` moves on a rename or a reorder too (`AMB-D-372`).
        //
        // **Not seeded.** When an existing value was last closed or reopened was never written down, and
        // `updated_at` would guess it from edits that were neither. NULL reads as predating every
        // reservation, which is the quiet side every other premise errs on.
        apply: Apply::Sql(
            "ALTER TABLE dimension_value ADD COLUMN closed_changed_at TEXT \
                 CHECK(closed_changed_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z');",
        ),
    },
    Step {
        to: 85,
        name: "give a built-in's library action, and a run's copy of one, the version of the definition it was written from",
        apply: Apply::Custom(give_the_builtins_a_version),
    },
    Step {
        to: 86,
        name: "add automation_action.draft, whether an action made on the spot is still being written",
        // `AMB-D-1005`. An action made where it is placed is born still being written, and its author
        // either finishes it or gives it up — the flag `task.draft` and `decision.draft` already are.
        //
        // **Seeded, and the seed is not a guess: `0` on every row.** An action that already exists was
        // written by a build with no such stage, so nobody is still deciding whether to keep it.
        apply: Apply::Custom(give_the_actions_a_draft_flag),
    },
    Step {
        to: 87,
        name: "add automation_run.pause_before_next_task, a run asked to pause before it takes its next task",
        // `AMB-D-1009`. Recorded on the run as `pause_requested` is, and read where the run next comes
        // to the built-in that takes a task.
        //
        // **Seeded, and the seed is not a guess: `0` on every row.** No build before this one could ask
        // for it.
        apply: Apply::Custom(give_the_runs_a_pause_before_next_task),
    },
    Step {
        to: 88,
        name: "add automation_run.pause_kind, which of the two pauses a paused run stopped at",
        // `AMB-D-1015`. Reaching `paused` clears both requests, and a run paused before its next task is
        // picked up again differently from one paused at the end of an action.
        //
        // **Seeded: `end_of_action` on every paused run, and nothing on the rest.** A run paused by an
        // older build cannot be told apart, and the end of an action is the pause that goes on from the
        // snapshot it already has — the one that is right for either.
        apply: Apply::Custom(say_which_pause_a_run_stopped_at),
    },
    Step {
        to: 89,
        name: "add the script a step is — its program, its arguments and its timeout — to automation_action_step and automation_run_def",
        // `AMB-D-1016`. A step is carried out by an agent, by a built-in, or now by a program Amenbo
        // starts, and a run's copy keeps the script as it stood at launch (`AMB-D-961`).
        //
        // **Seeded with nothing.** No build before this one could write a script, so every step and every
        // copy already there is not one.
        apply: Apply::Custom(give_the_steps_a_script),
    },
    Step {
        to: 90,
        name: "add the tails of a script step's standard output and standard error to automation_run_step",
        // `AMB-D-1016`. A script step's run keeps the last of what it wrote to each, so a failed run can
        // be read.
        //
        // **Seeded with nothing.** No build before this one could run a script, so every step already
        // run leaves both at ''.
        apply: Apply::Custom(keep_the_tails_of_a_script),
    },
    Step {
        to: 91,
        name: "keep automation_run_def.placement_id, automation_run_def.step_id and automation_placement_step.step_id as plain ids",
        // `AMB-D-1015`. The definition can be rewritten while a run goes, and a run under way matches
        // its copies to the values its wires carry by these ids — so taking off a placement, or deleting
        // a step, must not clear them.
        //
        // **What an earlier build already cleared stays NULL.** Nothing here says what it was.
        apply: Apply::Custom(keep_the_ids_a_run_was_copied_from),
    },
    Step {
        to: 92,
        name: "add automation_action_version, the saved versions of an action a person wrote, and automation_placement.version, the one a placement stands on",
        // An action a person wrote takes a version each time it is saved, and a placement points at one
        // of them, as a built-in's placement already points at one of its versions (`AMB-D-1000`).
        //
        // **Seeded with nothing.** No build before this one saved a version, so the table starts empty
        // and every placement already there stands on none.
        apply: Apply::Custom(give_the_actions_versions),
    },
    Step {
        to: 93,
        name: "add automation_version, the saved versions of an automation, and automation_run_def.automation_version, the one a run's copy was taken from",
        // An automation takes a version each time it is saved, and a run's copy records which one it
        // was taken from, beside the built-in's version it already records (`AMB-D-1000`).
        //
        // **Seeded with nothing.** No build before this one saved a version, so the table starts empty
        // and every copy already there was taken from none.
        apply: Apply::Custom(give_the_automations_versions),
    },
    Step {
        to: 94,
        name: "save what every automation, and every action a person wrote, already holds as its version 1, and point each placement on such an action at it",
        // An action a person wrote and an automation are started from a saved version, so what a store
        // already holds is saved once, and what is left unsaved is nothing. A built-in's placement stays
        // at NULL: its `action_id` already names one version (`AMB-D-1000`).
        apply: Apply::Custom(save_what_is_there_as_version_one),
    },
    Step {
        to: 95,
        name: "admit failed_check in automation_run.stopped_reason, and add automation_run.stopped_detail, what such a run did not pass",
        // A run that comes back to its entry is copied down afresh from a newer saved version, and fails
        // where that version does not pass the launch check, keeping what it did not pass.
        //
        // **Seeded with nothing.** The value and the column are new with this build, so no row carries
        // either.
        apply: Apply::Custom(admit_the_run_that_failed_the_check),
    },
    Step {
        to: 96,
        name: "put the tails of a script step's standard output and standard error into one column on automation_run_step",
        // `AMB-D-1016`. A script step's program prints both down one pipe, in the order it wrote them,
        // so its run keeps one tail of them.
        //
        // **Seeded: the two tails of each step already run, stdout's then stderr's.** The order they were
        // written in was not kept, and nothing here says what it was.
        apply: Apply::Custom(put_the_tails_of_a_script_together),
    },
    Step {
        to: 97,
        name: "add automation.allow_concurrent_runs, whether a run may start while another run of the automation is still going",
        // Kept on the automation, not on a saved version, as `archived` is.
        //
        // **Seeded, and the seed is not a guess: `1` on every row.** A build before this one started
        // every run it was asked for, however many were going (`AMB-D-947`).
        apply: Apply::Custom(let_the_automations_run_side_by_side),
    },
    Step {
        to: 98,
        name: "replace automation.allow_concurrent_runs with max_concurrent_runs, how many runs of the automation may be going at once",
        // One value, so a flag that refuses and a number that allows three cannot both be written.
        //
        // **Seeded, and the seed is not a guess.** A flag that allowed overlap is no limit (`NULL`); one
        // that refused it is a limit of `1`.
        apply: Apply::Custom(count_the_runs_side_by_side),
    },
    Step {
        to: 99,
        name: "add task.start_at and task.due_at, a start and a due date that carry a time, each refusing a row that also fills its day",
        // A task starts and is due on a day or at an instant, never both (`AMB-D-1082`).
        //
        // **Seeded with nothing.** A day already written stays a day: given a time, it would fall on
        // the day before or after for a reader in another zone.
        apply: Apply::Custom(give_the_task_dates_a_time),
    },
    Step {
        to: 100,
        name: "add automation_action.one_at_a_time and automation_action_version.one_at_a_time, whether one run at a time may be inside an action",
        // **Seeded with off.** No action asked for it before the column was declared, and a version
        // already saved is never rewritten, so it keeps what it meant: runs side by side.
        apply: Apply::Custom(let_an_action_take_one_run_at_a_time),
    },
    Step {
        to: 101,
        name: "add automation_run_def.action_id and automation_run_def.one_at_a_time, the action a run's copy stood on and whether it takes one run at a time",
        // **Left NULL and off.** A copy written before this held is not filled in from the placement it
        // names: that placement may be gone, or stand on another action by now, and a copy says only
        // what it was taken with. Off is what every action meant before v100.
        apply: Apply::Custom(copy_the_action_into_a_run),
    },
    Step {
        to: 102,
        name: "add automation_role, the roles defined in an automation, and automation_version.roles, the roles a saved version holds",
        // **Seeded with nothing.** No automation is given a role it did not have: an old definition is
        // not turned into roles. A version already saved holds none, `[]`.
        apply: Apply::Custom(give_the_automations_roles),
    },
    Step {
        to: 103,
        name: "add task.role_id, the role a task is worked under",
        // **Unseeded.** No task is given a role it was not given: nothing in an existing store says
        // which role a task belongs to — not its assignee, not its classification — so NULL is what
        // every task written before this means.
        apply: Apply::Custom(let_a_task_name_its_role),
    },
    Step {
        to: 104,
        name: "add automation.failures_to_kind and failures_to_role_id, where a failed round is filed",
        // **Unseeded.** Nothing in an existing store says who a failed round of an automation goes to,
        // so every automation written before this has nobody, and the launch check refuses it until
        // somebody says.
        apply: Apply::Custom(let_an_automation_name_where_failures_go),
    },
    Step {
        to: 105,
        name: "add automation.export_only, set on every automation written before",
        // **Seeded, and not converted.** Every automation already here was written before automations
        // had roles. Which axis of it becomes a role, and which of its lines hand on or sort out an
        // error, only the person who built it can say, so it is not turned into the new shape: it is
        // kept to be written out and rebuilt by hand, and is never launched or edited.
        apply: Apply::Custom(keep_the_old_automations_for_export),
    },
    Step {
        to: 106,
        name: "make automation.max_concurrent_runs required, 1 by default and at most 4",
        // Every run going at once holds an agent's terminal open in the app, and with no cap they pile
        // up until the app stops answering.
        //
        // **Seeded.** An automation with no limit is given the default of one, and one set past the cap
        // is brought down to it. One set within it keeps its number. The cap of 4 is a placeholder, not
        // a measurement (`model::MAX_CONCURRENT_RUNS_LIMIT`).
        apply: Apply::Custom(cap_the_runs_side_by_side),
    },
    Step {
        to: 107,
        name: "add the automation.trigger_ columns, what files a task on its own and starts a run with it",
        // **Unseeded.** No automation had a trigger before, so every one written before this has none,
        // and is started only by a person, as it always was.
        apply: Apply::Custom(let_an_automation_carry_a_trigger),
    },
    Step {
        to: 108,
        name: "widen automation.trigger_when_kind to admit idle, a trigger that fires when no run is under way",
        // **Unseeded.** Every trigger written before this is an `every`, and stays one.
        apply: Apply::Custom(let_a_trigger_wait_for_idle),
    },
    Step {
        to: 109,
        name: "add automation.stopped, an automation a person stopped from starting new rounds",
        // **Unseeded.** Nobody could stop an automation before, so every one written before this goes on
        // as it did.
        apply: Apply::Custom(let_a_person_stop_an_automation),
    },
    Step {
        to: 110,
        name: "add automation_run_def.roles and automation_run_task.role_id, the roles a run's copy starts and the role a round is worked under",
        // **Unseeded.** A run launched before this went round as its picture was drawn, never by a role,
        // so no copy of it starts a role's round and none of its rounds was worked under one.
        apply: Apply::Custom(let_a_run_go_round_by_role),
    },
    Step {
        to: 111,
        name: "add automation.trigger_condition_filter and _below, the tasks a trigger looks at first, and admit tasks in trigger_when_kind",
        // **Unseeded.** No trigger had a condition before, so every one written before this has none,
        // and keeps its kind.
        apply: Apply::Custom(let_a_trigger_look_at_the_tasks),
    },
    Step {
        to: 112,
        name: "add automation_run_task.incident_task_id, the task a failed round was filed as",
        // **Unseeded.** A round that failed before this handed its task to a person rather than filing
        // one, so there is nothing to point at.
        apply: Apply::Custom(let_a_round_name_its_incident),
    },
    Step {
        to: 113,
        name: "add automation.waits_for_task_since, since when Amenbo has been waiting for a task to start a run on",
        // **Unseeded.** Before this a run waited for a task at its entry, still running. Such a run is
        // left as it is: the next time the app opens its entry, it ends there and its automation is
        // marked as waiting in its place.
        apply: Apply::Custom(let_amenbo_wait_for_a_task),
    },
    Step {
        to: 114,
        name: "add automation.trigger_script_program, _args and _timeout_minutes, the program a trigger asks first, and admit script in trigger_when_kind",
        // **Unseeded.** No trigger had a script before, so every one written before this has none, and
        // keeps its kind.
        apply: Apply::Custom(let_a_trigger_ask_a_script),
    },
    Step {
        to: 115,
        name: "add automation.trigger_task_path and trigger_task_script_program, _args and _timeout_minutes, where a trigger's task is read from or written by, and admit file and script in trigger_task_kind",
        // **Unseeded.** Every trigger before this filed the title and notes written on it, so each keeps
        // `fixed` and has neither a file nor a program.
        apply: Apply::Custom(let_a_trigger_read_or_write_its_task),
    },
    Step {
        to: 116,
        name: "add automation.trigger_name and trigger_role_id, what a trigger is called and the role the task it files is worked under",
        // **Seeded blank.** No trigger had a name before, so each one already there is called '' and
        // files its task under no role, as it always has.
        apply: Apply::Custom(let_a_trigger_have_a_name_and_a_role),
    },
    Step {
        to: 117,
        name: "add the expected_minutes columns, how long a step is expected to take, to the step and its run's copy",
        // **Unseeded.** No step said how long it was expected to take before, so every one written
        // before this takes the default, and so does every copy a run took of one.
        apply: Apply::Custom(let_a_step_say_how_long_it_takes),
    },
    Step {
        to: 118,
        name: "add automation_run_pass, the tasks a round filed for another role to work",
        // **Seeded with nothing.** No round filed a task under another role before this, so there is no
        // task passed from one role to another to record.
        apply: Apply::Custom(let_a_round_pass_a_task_on),
    },
    Step {
        to: 119,
        name: "move an automation's trigger out of its automation.trigger_* columns into automation_trigger, so an automation can hold more than one",
        // **Seeded from what is there.** The trigger an automation already had becomes its first row:
        // asked, as it was, and with nothing filed yet, since no time it filed one was kept.
        apply: Apply::Custom(give_the_triggers_a_table_of_their_own),
    },
    Step {
        to: 120,
        name: "add automation_launch and automation_run.launch_id, the runs one launch starts side by side",
        // **Seeded.** Before this every run was a launch of its own, so each run still under way is
        // given a launch of its own, running or paused as it is. A run that is over is left in none.
        apply: Apply::Custom(let_a_launch_hold_its_runs),
    },
    Step {
        to: 121,
        name: "add automation_run_pass.placement_id, the spot whose step filed the task passed on",
        // **Left NULL on every row already there.** The step a pass was filed by is not kept anywhere a
        // row of v120 can be matched back to, and a spot guessed at would put another spot's title on
        // the build screen.
        apply: Apply::Custom(let_a_pass_say_which_spot_filed_it),
    },
    Step {
        to: 122,
        name: "add automation_trigger.condition_role_id, the role of the tasks a trigger's condition counts",
        // **Seeded with nothing.** No condition named a role before this, so each counts its tasks
        // whatever their role, as it did.
        apply: Apply::Custom(let_a_condition_count_one_role),
    },
    Step {
        to: 123,
        name: "add automation_role.headcount, how many are in a role, and drop automation.max_concurrent_runs",
        // **Every role is one, and so is every role a saved version holds.** The roles in a saved
        // version are written one too, so a draft read back is not taken for one changed since. How
        // many runs an automation had going at once is not carried over: it is the roles' headcount
        // from here on.
        apply: Apply::Custom(give_each_role_a_headcount),
    },
    Step {
        to: 124,
        name: "add task.made_in_run_step_id, the step of a run a task was filed in",
        // **Seeded with nothing.** Which step a task was filed in was not kept before this, so every
        // task already there says it was filed in none.
        apply: Apply::Custom(let_a_task_say_which_step_filed_it),
    },
    Step {
        to: 125,
        name: "index a run's steps and its copy of the automation by run",
        // Every read of a run seeks `automation_run_step` and `automation_run_def` by `run_id`, and
        // unindexed each one scans the whole table.
        //
        // **The version is what this step is for**, as at v28: both columns are there from the tables'
        // first shape, so the indexes are declared in `schema::EXTRA_SQL` and every open creates them.
        // The statements are repeated in frozen text rather than referenced, as every step's are.
        apply: Apply::Sql(
            "CREATE INDEX IF NOT EXISTS automation_run_step_by_run ON automation_run_step(run_id, seq); \
             CREATE INDEX IF NOT EXISTS automation_run_def_by_run ON automation_run_def(run_id);",
        ),
    },
    Step {
        to: 126,
        name: "add automation_run_step.exit_code, what the program of an agent's step that failed its run exited with",
        // **Left NULL on every row already there.** No code a program exited with was kept before this.
        apply: Apply::Custom(let_a_step_keep_its_exit_code),
    },
    Step {
        to: 127,
        name: "give every automation with no role one role, of one, starting where its entry's line for a task taken goes",
        // **Seeded from what is there**, in the draft and in the newest saved version alike. The role is
        // named after its automation, holds one, and starts at the placement the line out of the entry's
        // way out for a task taken (`V127_TAKEN`) goes to — nowhere where there is no such line. No task
        // is touched.
        apply: Apply::Custom(give_every_automation_a_role),
    },
    Step {
        to: 128,
        name: "add automation_run.role_id, the role a run is a seat of, given to each run under way from its last round",
        // **Filled only on the runs under way** (`running`, `paused`): the role of the last of their rounds
        // that was worked under one, else the first role of their automation that names where its round
        // starts. A run that has ended is left NULL. No task is touched.
        apply: Apply::Custom(seat_every_run_under_way),
    },
    Step {
        to: 129,
        name: "add automation_role.take_order, the order a role takes its tasks in",
        // **Every role takes them by priority**, and so does every role a saved version holds, so a draft
        // is not taken for one changed since. No task is touched: the order a person put tasks in by
        // hand is the `task.order_key` already there.
        apply: Apply::Custom(give_each_role_a_take_order),
    },
    Step {
        to: 130,
        name: "add automation_launch_role, how many are in each role for one launch, copied from the definition when it opens",
        // **Seeded only for the launches not ended** (`running`, `paused`): each role of the automation's
        // newest saved version — its draft where nothing is saved — at the headcount written there, which
        // is what the launch sat in until now. An ended launch is given none. No task is touched.
        apply: Apply::Custom(give_each_launch_its_headcount),
    },
    Step {
        to: 131,
        name: "add automation_launch_role.held, a role stopped taking tasks for one launch",
        // **Seeded, and the seed is not a guess: `0` on every row.** No build before this one could stop
        // a role on its own. No task is touched.
        apply: Apply::Custom(give_each_launch_role_a_hold),
    },
    Step {
        to: 132,
        name: "drop automation.entry_placement_id, automation_version.entry_placement_id and automation_run_def.entry, the start the whole automation had",
        // **Each role starts its round where it says, and nothing else names a start** (`AMB-D-1123`).
        // An entry that takes a task is carried onto the first role of an automation none of whose
        // roles names a start, in its draft and its newest saved version. No task is touched.
        apply: Apply::Custom(take_the_entry_off_the_automation),
    },
    Step {
        to: 133,
        name: "add automation_run_task.seat, the seat a failed round failed in",
        // **Not seeded: NULL on every row.** The order runs left their seats in within one second was
        // not kept, so no seat can be told for a round that failed before. No task is touched.
        apply: Apply::Custom(let_a_round_name_its_seat),
    },
    Step {
        to: 134,
        name: "take back each role v127 started past the built-in that takes a task, onto that built-in",
        // **Only a role whose start is where the built-in's line for a task taken goes is moved**, in the
        // draft and in the newest saved version alike, back onto the built-in the line leaves. A role
        // that starts there already, or anywhere no such line goes, is left as it is. No task is touched.
        apply: Apply::Custom(take_back_where_a_role_starts),
    },
    Step {
        to: 135,
        name: "drop automation.waits_for_task_since, the wait for a task the whole automation was in",
        // **Each role's free seat is filled once a task of its own turns up, and nothing waits for the
        // whole automation** (`AMB-D-1126`). An automation that was waiting has its launch standing
        // filled from now on. No task is touched.
        apply: Apply::Custom(take_the_wait_off_the_automation),
    },
    Step {
        to: 136,
        name: "add automation_failure_value, the classification a failed round's task is filed with",
        // **Not seeded: no row for any automation.** Which value of an axis a failed round's task should
        // carry is the person's to say, not Amenbo's to guess. An automation in a project with a required
        // axis is refused at its next save and launch until a person says. No task is touched.
        apply: Apply::Sql(
            "CREATE TABLE IF NOT EXISTS automation_failure_value (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    automation_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    dimension_id BIGINT NOT NULL DEFAULT 0 REFERENCES dimension(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    value_id BIGINT NOT NULL DEFAULT 0 REFERENCES dimension_value(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    UNIQUE (automation_id, dimension_id)
);",
        ),
    },
    Step {
        to: 137,
        name: "add automation_role.starts_by, how a role starts its round",
        // **Every role starts by a task**, and so does every role a saved version holds, so a draft is
        // not taken for one changed since. That is how every role started until now. No task is touched.
        apply: Apply::Custom(let_each_role_start_by_a_task),
    },
    Step {
        to: 138,
        name: "take the setting for when there is no task to take, and the way out for it, off the built-in that takes a task",
        // **A role whose round starts at the built-in that takes a task always waits for one**
        // (`AMB-D-1130`), so the setting that chose whether it waits and the way out it left by when it
        // did not are gone (`AMB-D-1131`): off the library's action and its step, the answers and the
        // lines on every automation, in the draft and in every saved version. No task is touched.
        apply: Apply::Custom(take_the_way_out_for_nothing_to_take_off),
    },
    Step {
        to: 139,
        name: "add what a trigger hands on beside its title and notes, and what a run was handed by the trigger that started it",
        // **Every trigger hands on no data and no file, and every run was handed nothing** — which is
        // what each did until now: a trigger's title and notes went only to the task it filed. No task
        // is touched.
        apply: Apply::Custom(add_what_a_trigger_hands_on),
    },
    Step {
        to: 140,
        name: "add automation_run.trigger_id and automation_run.incident_task_id, the trigger that started a run and the task filed where it failed",
        // **Unseeded.** A run a trigger started before this was told from no other, and one that failed
        // filed nothing, so there is nothing to point at: no trigger is held back by a run of the past.
        apply: Apply::Custom(let_a_run_name_its_trigger_and_incident),
    },
    Step {
        to: 141,
        name: "admit asked in automation_trigger.task_kind, a trigger handing on what its own script writes",
        // **Every trigger keeps the kind it had** — `asked` is only added to the kinds a trigger may
        // have, so no row is written. No task is touched.
        apply: Apply::Custom(admit_what_the_asking_script_writes),
    },
    Step {
        to: 142,
        name: "add automation_trigger.task_key and automation_run.start_key, the key a trigger hands on and the one a run was started with",
        // **Every trigger hands on no key, and every run was started with none** — so no run under way
        // holds a trigger back. No task is touched.
        apply: Apply::Custom(add_the_key_a_trigger_hands_on),
    },
    Step {
        to: 143,
        name: "add automation_trigger.task_priority and automation_trigger_value, the priority and the classification of the task a trigger files",
        // **Not seeded: every trigger files its task with no priority and no classification**, as each
        // did until now. Which value of an axis the task should carry is the person's to say, not
        // Amenbo's to guess. A trigger in a project with a required axis is refused at its next save and
        // start until a person says. No task is touched.
        apply: Apply::Custom(let_a_trigger_classify_its_task),
    },
    Step {
        to: 144,
        name: "add automation.run_limit, automation_version.run_limit and automation_launch.run_limit, the most runs that go at once",
        // **Every automation, saved version and launch has no limit** — as many runs go at once as the
        // roles' headcounts come to, as before. No task is touched.
        apply: Apply::Custom(add_the_run_limit),
    },
    Step {
        to: 145,
        name: "add automation_trigger.refused_at and refused_why, when a trigger last could not start a run and why",
        // **Unseeded.** A trigger that could not start a run left only a line in the log, so every
        // trigger reads as having no such time. No task is touched.
        apply: Apply::Custom(let_a_trigger_keep_why_it_could_not_start),
    },
    Step {
        to: 146,
        name: "add automation_trigger.waiting_since, since when a trigger has been held back by the run limit alone",
        // **Unseeded.** No trigger was ever held back by the run limit with a time kept, so every trigger
        // reads as not waiting; the next look finds the ones that are. No task is touched.
        apply: Apply::Custom(let_a_trigger_keep_since_when_it_waits),
    },
    Step {
        to: 147,
        name: "bring the ways out of every built-in that splits by an axis to the axis's values as they stand",
        // **Only the split's own ways out move**, on the library action and its step, with the lines
        // hanging on a way out that goes. Placements, saved versions and runs' copies are not touched,
        // and no task is.
        apply: Apply::Custom(bring_the_splits_to_their_axes),
    },
    Step {
        to: 148,
        name: "let go of what an ended run kept of its steps: their executions, values, attachments and the run's copies of the definitions",
        // **Only a run that has ended** (`completed`, `failed`, `canceled`) is let go of, and only its
        // detail: the run's own row, its rounds (`automation_run_task`, which the runs of a task and the
        // failures in a row are read from), what its rounds passed on and the files on the run itself
        // stay. A run still going keeps everything. A round closed from now on lets go of the same detail
        // as it closes; this step is for what piled up before that.
        //
        // The order is the one a closing round lets go in: the values, then the values elsewhere that
        // were handed on from a step going here are cut loose (a file's attachment with it), then the
        // steps' attachments with their words in the index, then the steps, then the copies. A task or a
        // comment that named a step going here keeps its row and forgets the step. No `updated_at` is
        // moved. The rows it rewrites and deletes go on the change feed with the step, as every step's do
        // (`run`), so the Viewer's carrier sends those tasks, comments and attachments and nothing else.
        // A store that ran this step before that wrote nothing to the feed, and it is not sent again: the
        // phone reads neither column nor a step's attachments.
        //
        // **The blobs stay on disk.** An attachment's file may be shared with another's, and a file
        // removed here would not come back if the migration failed and the store were restored from the
        // pre-migration backup; the blob collector finds the ones nothing names any more.
        //
        // **The columns that point at the rows going get an index for this step only.** None of them has
        // one, so each `WHERE … IN` and each foreign-key check on a parent row going read the whole child
        // table, and on a store with tens of thousands of steps this step ran for many minutes; with the
        // indexes it takes seconds. They are dropped at the end, so the store leaves this step in the
        // shape frozen for v148, the same as v147's.
        //
        // **The index on `automation_run_step.run_def_id` is made only where the column is there**: a
        // store raised from before the automation tables were created has them created in the live shape,
        // which v154 took the column out of (`let_go_of_what_ended_runs_kept`).
        apply: Apply::Custom(let_go_of_what_ended_runs_kept),
    },
    Step {
        to: 149,
        name: "add viewer_send.strays, strays_read_to and strays_gone_at, what this device found and deleted of the server's leftover run rows",
        // **Unseeded.** No server has been read for leftover run rows yet, so the row already there reads
        // as "not read yet" and "not deleted yet"; the next turn finds out. No task is touched.
        apply: Apply::Custom(let_the_carrier_keep_the_servers_leftover_runs),
    },
    Step {
        to: 150,
        name: "add feed_reader, the change feed's registered readers, and move viewer_send.cursor into it as the Viewer's line",
        // `AMB-D-582`, as amended: a reader that keeps its place in the store is one the trim can see. The
        // Viewer's carrier is the first, and the cursor it kept beside its other numbers moves over as it
        // stands — no record is read again and none is skipped.
        apply: Apply::Custom(register_the_viewer_as_a_feed_reader),
    },
    Step {
        to: 151,
        name: "add viewer_send.keys_kept and reread_waits, what the deleting of the server's leftover run rows counted and held back",
        // **A deleting part way through is read again from the beginning**, so the count starts where the
        // reading does: going on from the middle would count low by the pages behind it, and a `reread`
        // sent on that count could spend more than the day has left. The keys already deleted are gone,
        // so reading those pages again writes nothing. No task is touched.
        apply: Apply::Custom(let_the_carrier_count_what_the_reread_would_cost),
    },
    Step {
        to: 152,
        name: "lay the file out for incremental vacuum, so the pages deleted rows free go back to the OS",
        // **Nothing in the transaction.** What lays the file out is a `VACUUM`, which no transaction may
        // hold, so it follows the chain (`run`, `StoreEngine::lay_out_for_incremental_vacuum`). The step
        // is what makes the chain run once on every store born before, and with it that `VACUUM`: the
        // detail of finished runs, let go of as runs end, is most of a long-used store's file, and
        // without the layout the pages it leaves free never leave the file.
        apply: Apply::Sql(""),
    },
    Step {
        to: 153,
        name: "read the server for leftover automation rows again, now that an automation's launch rows are among them",
        // **Sent back to "not read yet".** A device that read its server, or deleted what it found, did
        // so while only `automation_run*` keys counted, so the launch rows an older build placed are still
        // there; reading again from the beginning finds and deletes them. What the day spent and where the
        // sending stands stay as they are. No task is touched.
        apply: Apply::Custom(read_the_server_again_for_leftover_launches),
    },
    Step {
        to: 154,
        name: "point each run at the saved version it reads, and each step execution at the step of that version it ran, in place of the run's copies",
        // `AMB-D-1219`: a run copies nothing of the definition any more, and reads the saved version it
        // names as it stands. The copies already written stay where they are (`automation_run_def`) —
        // what is read off them here is which version each run and each step execution was on — and went
        // a few at a time as runs ended, not here (`AMB-D-1166`), before v166 dropped the table. No task
        // is touched.
        apply: Apply::Custom(point_each_run_at_its_version),
    },
    Step {
        to: 155,
        name: "add automation_action_step.clean_room, whether an agent step is run in a clean room",
        // **Off on every step already there.** No step was run in a clean room before, so each one goes
        // on running as it did. A run reads it off the saved version it points at (`AMB-D-1219`), so the
        // run's old copies are not given it. No task is touched.
        apply: Apply::Custom(let_a_step_run_in_a_clean_room),
    },
    Step {
        to: 156,
        name: "add automation_step_file, the files a step is handed to read, automation_action_version.files, and automation_port.place_at and ext, where a file output is put back",
        // **Seeded with nothing.** No step was handed a file to read before, so every step has none, and
        // every version already saved holds `[]`. No file output said where its file goes, so each one
        // leaves its file where it was written, named `.md`. A run reads these off the saved version it
        // points at (`AMB-D-1219`), so the run's old copies are not given them. No task is touched.
        apply: Apply::Custom(hand_a_step_files_to_read),
    },
    Step {
        to: 157,
        name: "add automation_run_step.placed, the files a clean-room step was handed in its room",
        // **'' on every step already there.** No step was run in a clean room before, so none had a
        // file put down. No task is touched.
        apply: Apply::Custom(let_a_step_keep_what_was_placed),
    },
    Step {
        to: 158,
        name: "add automation_run_step.room, where a clean-room step's room is",
        // **'' on every step already there.** No step was run in a clean room before, so none had a
        // room made for it. No task is touched.
        apply: Apply::Custom(let_a_step_keep_its_room),
    },
    Step {
        to: 159,
        name: "add automation_step_mcp, the MCP servers a clean-room step is handed, and automation_action_version.mcp",
        // **Seeded with nothing.** No step was handed an MCP server before, so every step has none, and
        // every version already saved holds `[]`. A run reads these off the saved version it points at
        // (`AMB-D-1219`), so the run's old copies are not given them. No task is touched.
        apply: Apply::Custom(hand_a_step_mcp_servers),
    },
    Step {
        to: 160,
        name: "add automation_port.fills, and give every error way out the three outputs Amenbo fills when its step falls over",
        // `AMB-D-1234`. Every error way out — of a step, of an action, of a built-in's action — and every
        // one a saved version of an action holds is given the kind, the reason and the time, none of
        // them required, so no line drawn before stops standing. A person's output already under one of those
        // names on an error way out is renamed. No task is touched.
        apply: Apply::Custom(give_each_error_way_out_its_failure_outputs),
    },
    Step {
        to: 161,
        name: "rename the built-in that splits by an axis from 分類で分ける to 分類で分岐する",
        // `AMB-D-1234`. Only the name moves: the key `split_by_dim`, its way out for a task carrying no
        // value and every line drawn from it stay. No task is touched.
        apply: Apply::Custom(rename_the_split_by_an_axis),
    },
    Step {
        to: 162,
        name: "add automation_port.room_path and automation_step_file.room_path, where a clean-room step's file is put inside the room",
        // `AMB-D-1240`. Every row written before says nothing: what is filled in for them is a later
        // step's. No task is touched.
        apply: Apply::Custom(say_where_a_file_goes_in_the_room),
    },
    Step {
        to: 163,
        name: "say where each file of a clean-room step already there goes inside the room",
        // `AMB-D-1240`. Every input carrying a value or a file, every file output a person declared on a
        // way out other than the error one, and every file handed to read, of a step run in a clean room,
        // is given a path — on the live rows and in each saved version of an action alike, so an action
        // nobody touched since its last save stays saved, and saving asks every row for one from here on.
        // A path already said is kept. No task is touched.
        apply: Apply::Custom(say_where_each_file_already_there_goes_in_the_room),
    },
    Step {
        to: 164,
        name: "drop automation_step_file.optional, as every file a step is handed to read is required",
        // `AMB-D-1246`. A file to read not there stops the step whatever the column says, so the rows lose
        // nothing. The word left in a saved version's files and a run's old copies is read past, and is
        // not rewritten. No task is touched.
        apply: Apply::Custom(drop_whether_a_file_to_read_is_optional),
    },
    Step {
        to: 165,
        name: "add automation_port.rewrites_kind and rewrites_id, the file of the clean room a file output rewrites in place",
        // `AMB-D-1245`. Every row written before rewrites nothing, so a saved version and a run's old
        // copies lose nothing either. No task is touched.
        apply: Apply::Custom(say_which_file_an_output_rewrites),
    },
    Step {
        to: 166,
        name: "drop automation_run_def, the copies of a run's steps nothing writes or reads any more",
        // `AMB-D-1219`. A run reads the saved version it points at, and the copies were let go as each run
        // ended, so the table is empty by now; any row still there goes with it. The feed's rows naming it
        // go too. No task is touched.
        apply: Apply::Custom(drop_the_copies_of_a_runs_steps),
    },
];

/// The name the built-in that splits by an axis was written under before v161.
const V161_SPLIT_BY_DIM_BEFORE: &str = "分類で分ける";

/// The name v161 gives it, so it reads beside the built-in that branches on its input (`AMB-D-1234`).
const V161_SPLIT_BY_DIM_AFTER: &str = "分類で分岐する";

/// v161: **the built-in that splits by an axis is renamed** from [`V161_SPLIT_BY_DIM_BEFORE`] to
/// [`V161_SPLIT_BY_DIM_AFTER`] (`AMB-D-1234`). The screen reads a built-in's name through the Japanese
/// dictionary (`AMB-D-964`), so a row left under the old name would show untranslated.
///
/// What is renamed, wherever it still holds the old name — found through the `builtin` key
/// [`V147_SPLIT_BY_DIM`], so a person's action under the same name keeps its own:
///
/// - each library action of the built-in, and its one step;
/// - that step in every saved version of those actions, so a draft that read as its newest version
///   still does (`ops::automation::unsaved`);
/// - a run's copy of that step, so a run that has ended still draws the name the screen translates.
///
/// **A name a person gave the action is kept.** The action keeps its version, its ways out, their ids
/// and every line drawn from them. No `updated_at` is moved.
fn rename_the_split_by_an_axis(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let actions: Vec<i64> = {
        let mut stmt = tx.prepare("SELECT id FROM automation_action WHERE builtin = ?1 ORDER BY id")?;
        let rows = stmt.query_map([V147_SPLIT_BY_DIM], |r| r.get::<_, i64>(0))?;
        rows.collect::<std::result::Result<Vec<i64>, _>>()?
    };
    if actions.is_empty() {
        return Ok(());
    }
    let list = actions.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    tx.execute(
        &format!("UPDATE automation_action SET name = ?1 WHERE id IN ({list}) AND name = ?2"),
        rusqlite::params![V161_SPLIT_BY_DIM_AFTER, V161_SPLIT_BY_DIM_BEFORE],
    )?;
    tx.execute(
        &format!("UPDATE automation_action_step SET name = ?1 WHERE action_id IN ({list}) AND name = ?2"),
        rusqlite::params![V161_SPLIT_BY_DIM_AFTER, V161_SPLIT_BY_DIM_BEFORE],
    )?;
    tx.execute(
        "UPDATE automation_run_def SET name = ?1 WHERE builtin = ?2 AND name = ?3",
        rusqlite::params![V161_SPLIT_BY_DIM_AFTER, V147_SPLIT_BY_DIM, V161_SPLIT_BY_DIM_BEFORE],
    )?;

    let mut versions: Vec<(i64, String)> = Vec::new();
    {
        let mut stmt = tx.prepare(&format!(
            "SELECT id, steps FROM automation_action_version WHERE action_id IN ({list}) ORDER BY id"
        ))?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        for row in rows {
            versions.push(row?);
        }
    }
    for (version_id, steps) in versions {
        let Ok(mut steps) = serde_json::from_str::<Vec<serde_json::Value>>(&steps) else { continue };
        let mut renamed = false;
        for step in &mut steps {
            if step.get("name").and_then(serde_json::Value::as_str) == Some(V161_SPLIT_BY_DIM_BEFORE) {
                step["name"] = serde_json::Value::from(V161_SPLIT_BY_DIM_AFTER);
                renamed = true;
            }
        }
        if renamed {
            tx.execute(
                "UPDATE automation_action_version SET steps = ?1 WHERE id = ?2",
                rusqlite::params![serde_json::Value::Array(steps).to_string(), version_id],
            )?;
        }
    }
    Ok(())
}

/// v164: **`automation_step_file.optional` gone** (`AMB-D-1246`): a step is stopped where any file it
/// reads is not there, so the column says nothing any more. A saved version's `files` and a run's old
/// copies (`automation_run_def.files`) still say `"optional"` on a file where it was on, and are left
/// so: the word is read past.
///
/// **Dropped only where there**, v68's guard and for v53's reason.
fn drop_whether_a_file_to_read_is_optional(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if column_names(tx, "automation_step_file")?.iter().any(|c| c == "optional") {
        tx.execute_batch("ALTER TABLE automation_step_file DROP COLUMN optional;")?;
    }
    Ok(())
}

/// v165: `automation_port.rewrites_kind` and `automation_port.rewrites_id`, **the file of the clean room
/// a file output rewrites in place** (`AMB-D-1245`): an input of the same step carrying a file, or a file
/// the step is handed. Every row written before is left `NULL`, rewriting nothing.
///
/// **Appended only where missing**, v68's guard and for v53's reason. `automation_run_def` is not given
/// them, as v162 gave it nothing: nothing writes or reads that table's rows any more (`AMB-D-1219`).
fn say_which_file_an_output_rewrites(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let columns = column_names(tx, "automation_port")?;
    if !columns.iter().any(|c| c == "rewrites_kind") {
        tx.execute_batch(
            "ALTER TABLE automation_port ADD COLUMN rewrites_kind TEXT CHECK(rewrites_kind IN ('input', 'file'));",
        )?;
    }
    if !columns.iter().any(|c| c == "rewrites_id") {
        tx.execute_batch("ALTER TABLE automation_port ADD COLUMN rewrites_id BIGINT;")?;
    }
    Ok(())
}

/// v166: **`automation_run_def` gone**, with its index `automation_run_def_by_run` (`AMB-D-1219`). A run
/// reads its steps off the saved version it points at (`automation_run.automation_version`), so nothing
/// has written a row since v154, and each run let some of the old ones go as it ended. What is left is
/// read by nobody, and goes with the table.
///
/// **Dropped only where there**, v68's guard and for v53's reason.
///
/// **The feed's rows naming it go too**, for v63's reason: `sync records` answers only to the datasets
/// the registry declares, and the table has left it. The Viewer was never sent its rows (`AMB-D-1166`), so
/// no row of the feed is written for what goes.
fn drop_the_copies_of_a_runs_steps(ctx: &Ctx<'_>) -> Result<()> {
    if table_is_here(ctx.tx, "automation_run_def")? {
        ctx.tx.execute_batch("DROP TABLE automation_run_def;")?;
    }
    ctx.tx.execute_batch("DELETE FROM change_feed WHERE dataset = 'automation_run_def';")?;
    Ok(())
}

/// v162: `automation_port.room_path` and `automation_step_file.room_path`, **where a clean-room step's
/// file is put inside the room's temporary folder** (`AMB-D-1240`). Every row written before is left
/// `NULL`.
///
/// **Appended only where missing**, v68's guard and for v53's reason. `automation_run_def` is not given
/// them, as v156 gave it nothing: nothing writes or reads that table's rows any more (`AMB-D-1219`).
fn say_where_a_file_goes_in_the_room(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    for table in ["automation_port", "automation_step_file"] {
        if !column_names(tx, table)?.iter().any(|c| c == "room_path") {
            tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN room_path TEXT;"))?;
        }
    }
    Ok(())
}

/// The extension v163 names an input carrying a value with, as the room names the file it writes one to.
const V163_TEXT_EXT: &str = ".md";

/// The extension v163 names a file output with where it says neither an extension nor a place with one.
const V163_OUT_EXT: &str = ".md";

/// What a file of a clean-room step v163 gives a path to is, and so what the path is made from.
enum V163Room {
    /// An input carrying a value: its declared name and [`V163_TEXT_EXT`].
    Value,
    /// An input carrying a file: its declared name alone. What the file is is known only once a run
    /// hands one, so no extension is made up for it.
    FileIn,
    /// A file output a person declared, with the extension its file is named with.
    FileOut(String),
    /// A file handed to read, with its path in the working folder.
    Read(String),
}

/// One file a clean-room step has in its room, as v163 reads it off the rows or off a saved version:
/// the name it is declared under, what it is, and the path it says already, if any.
struct V163File {
    name: String,
    room: V163Room,
    path: Option<String>,
}

/// v163: **where each file of a clean-room step already there goes inside the room** (`AMB-D-1240`) — on
/// the rows v162 left `NULL`, and in each saved version of an action, which a run reads (`AMB-D-1219`).
/// A step not run in a clean room, an output on the error way out, an output Amenbo fills and a value
/// output say none, as a person may not write one on them.
///
/// **What each is given** ([`v163_paths`]): an input carrying a value, its declared name and `.md`; an
/// input carrying a file, its declared name alone; a file output, its declared name and the extension
/// its file has been named with ([`v163_out_ext`]); a file handed to read, its path in the working
/// folder. A `/` or a `\` in a name is written `_`, so a name makes one file at the top of the room.
///
/// **A saved version is given paths by the same rule, read in the same order**, so a version and the
/// rows it was saved from are still the same JSON (`ops::automation::action_unsaved`). No `updated_at`
/// is moved. A path already said is kept, and is in the way of the paths given.
fn say_where_each_file_already_there_goes_in_the_room(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let steps: Vec<i64> = {
        let mut stmt = tx.prepare("SELECT id FROM automation_action_step WHERE clean_room = 1 ORDER BY id")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for step in steps {
        // The rows of the step, each with the table it is in: listed as the save asks them, inputs, then
        // the outputs of each way out, then the files handed to read.
        let mut rows: Vec<(&str, i64, V163File)> = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT id, name, kind, room_path FROM automation_port \
                 WHERE owner_kind = 'step' AND owner_id = ?1 AND direction = 'in' AND kind IN ('value', 'file') \
                 ORDER BY order_key, id",
            )?;
            let found = stmt.query_map([step], |r| {
                let kind: String = r.get(2)?;
                let room = if kind == "value" { V163Room::Value } else { V163Room::FileIn };
                Ok((r.get::<_, i64>(0)?, V163File { name: r.get(1)?, room, path: r.get(3)? }))
            })?;
            for row in found {
                let (id, file) = row?;
                rows.push(("automation_port", id, file));
            }
        }
        {
            let mut stmt = tx.prepare(
                "SELECT p.id, p.name, p.ext, p.place_at, p.room_path FROM automation_exit x \
                 JOIN automation_port p ON p.owner_kind = 'exit' AND p.owner_id = x.id \
                 WHERE x.owner_kind = 'step' AND x.owner_id = ?1 AND x.name <> '*' \
                   AND p.direction = 'out' AND p.kind = 'file' AND p.fills IS NULL \
                 ORDER BY x.order_key, x.id, p.order_key, p.id",
            )?;
            let found = stmt.query_map([step], |r| {
                let (ext, place_at): (Option<String>, Option<String>) = (r.get(2)?, r.get(3)?);
                let room = V163Room::FileOut(v163_out_ext(ext.as_deref(), place_at.as_deref()));
                Ok((r.get::<_, i64>(0)?, V163File { name: r.get(1)?, room, path: r.get(4)? }))
            })?;
            for row in found {
                let (id, file) = row?;
                rows.push(("automation_port", id, file));
            }
        }
        {
            let mut stmt = tx.prepare(
                "SELECT id, name, path, room_path FROM automation_step_file WHERE step_id = ?1 ORDER BY order_key, id",
            )?;
            let found = stmt.query_map([step], |r| {
                Ok((r.get::<_, i64>(0)?, V163File { name: r.get(1)?, room: V163Room::Read(r.get(2)?), path: r.get(3)? }))
            })?;
            for row in found {
                let (id, file) = row?;
                rows.push(("automation_step_file", id, file));
            }
        }
        let files: Vec<&V163File> = rows.iter().map(|(_, _, file)| file).collect();
        for ((table, id, _), path) in rows.iter().zip(v163_paths(&files)) {
            let Some(path) = path else { continue };
            tx.execute(
                &format!("UPDATE {table} SET room_path = ?1 WHERE id = ?2"),
                rusqlite::params![path, id],
            )?;
        }
    }

    let versions: Vec<(i64, String, String, String, String)> = {
        let mut stmt = tx.prepare("SELECT id, steps, exits, ports, files FROM automation_action_version ORDER BY id")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (version_id, steps, exits, ports, files) in versions {
        let Ok(steps) = serde_json::from_str::<Vec<serde_json::Value>>(&steps) else { continue };
        let Ok(exits) = serde_json::from_str::<Vec<serde_json::Value>>(&exits) else { continue };
        let Ok(mut ports) = serde_json::from_str::<Vec<serde_json::Value>>(&ports) else { continue };
        let Ok(mut files) = serde_json::from_str::<Vec<serde_json::Value>>(&files) else { continue };
        if !v163_version_paths(&steps, &exits, &mut ports, &mut files) {
            continue;
        }
        tx.execute(
            "UPDATE automation_action_version SET ports = ?1, files = ?2 WHERE id = ?3",
            rusqlite::params![
                serde_json::Value::Array(ports).to_string(),
                serde_json::Value::Array(files).to_string(),
                version_id
            ],
        )?;
    }
    Ok(())
}

/// **One saved version's ports and files, given paths in the room as v163 gives the rows** — `false`
/// where it holds nothing to give one to. Each list is read in the order the rows are: by `order_key`,
/// then `id`, the outputs way out by way out in the order of `exits`.
fn v163_version_paths(
    steps: &[serde_json::Value],
    exits: &[serde_json::Value],
    ports: &mut [serde_json::Value],
    files: &mut [serde_json::Value],
) -> bool {
    let id = |v: &serde_json::Value| v["id"].as_i64();
    let text = |v: &serde_json::Value, key: &str| v[key].as_str().map(str::to_string);
    let listed = |v: &serde_json::Value| (text(v, "order_key").unwrap_or_default(), id(v).unwrap_or(0));
    let in_order = |mut at: Vec<usize>, of: &[serde_json::Value]| {
        at.sort_by_key(|&i| listed(&of[i]));
        at
    };
    let mut changed = false;
    for step in steps.iter().filter(|s| s["clean_room"] == true) {
        let Some(step_id) = id(step) else { continue };
        let on = |p: &serde_json::Value, owner_kind: &str, owner: i64| {
            p["owner_kind"] == owner_kind && p["owner_id"].as_i64() == Some(owner)
        };
        let inputs = (0..ports.len())
            .filter(|&i| on(&ports[i], "step", step_id) && ports[i]["direction"] == "in")
            .filter(|&i| ports[i]["kind"] == "value" || ports[i]["kind"] == "file")
            .collect();
        // (whether it is a port, where it is in its list)
        let mut held: Vec<(bool, usize)> = in_order(inputs, &*ports).into_iter().map(|i| (true, i)).collect();
        let ways_out = (0..exits.len()).filter(|&i| on(&exits[i], "step", step_id) && exits[i]["name"] != "*").collect();
        for x in in_order(ways_out, exits) {
            let Some(exit) = id(&exits[x]) else { continue };
            let outs = (0..ports.len())
                .filter(|&i| on(&ports[i], "exit", exit) && ports[i]["direction"] == "out" && ports[i]["kind"] == "file")
                .filter(|&i| ports[i].get("fills").is_none_or(serde_json::Value::is_null))
                .collect();
            held.extend(in_order(outs, &*ports).into_iter().map(|i| (true, i)));
        }
        let reads = (0..files.len()).filter(|&i| files[i]["step_id"].as_i64() == Some(step_id)).collect();
        held.extend(in_order(reads, &*files).into_iter().map(|i| (false, i)));

        let read: Vec<V163File> = held
            .iter()
            .map(|&(is_port, i)| {
                let row = if is_port { &ports[i] } else { &files[i] };
                let name = text(row, "name").unwrap_or_default();
                let room = match (is_port, row["direction"].as_str(), row["kind"].as_str()) {
                    (false, _, _) => V163Room::Read(text(row, "path").unwrap_or_default()),
                    (true, Some("in"), Some("value")) => V163Room::Value,
                    (true, Some("in"), _) => V163Room::FileIn,
                    (true, _, _) => V163Room::FileOut(v163_out_ext(
                        text(row, "ext").as_deref(),
                        text(row, "place_at").as_deref(),
                    )),
                };
                V163File { name, room, path: text(row, "room_path") }
            })
            .collect();
        let refs: Vec<&V163File> = read.iter().collect();
        for (&(is_port, i), path) in held.iter().zip(v163_paths(&refs)) {
            let Some(path) = path else { continue };
            let row = if is_port { &mut ports[i] } else { &mut files[i] };
            row["room_path"] = serde_json::Value::from(path);
            changed = true;
        }
    }
    changed
}

/// The extension a file output's file is named with, its dot included: the one it says, or that of the
/// place its file is put back at, or [`V163_OUT_EXT`] — what the room named it with until v163, frozen.
fn v163_out_ext(ext: Option<&str>, place_at: Option<&str>) -> String {
    let from_place = || {
        let ext = Path::new(place_at?).extension()?;
        Some(format!(".{}", ext.to_string_lossy()))
    };
    ext.filter(|ext| !ext.is_empty()).map(str::to_string).or_else(from_place).unwrap_or_else(|| V163_OUT_EXT.to_string())
}

/// **The path v163 gives each of one step's files**, in the order they come — `None` for one that says a
/// path already. What each would be given is in [`say_where_each_file_already_there_goes_in_the_room`].
///
/// **No two overlap** ([`v163_overlap`]): a path already said is in the way first, then the files handed
/// to read take theirs — the path in the working folder, which the person wrote and a prompt may name —
/// and then the inputs and outputs, in the order they come. One in the way of an earlier one is numbered:
/// `-2` before its extension (`draft-2.md`), then `-3`, and so on; where that cannot clear it, because a
/// folder of its path is another's file, the first folder is numbered instead (`src-2/score.abc`).
fn v163_paths(files: &[&V163File]) -> Vec<Option<String>> {
    let mut taken: Vec<String> = files.iter().filter_map(|f| f.path.clone()).collect();
    let mut given: Vec<Option<String>> = vec![None; files.len()];
    let reads_first = (0..files.len())
        .filter(|&i| matches!(files[i].room, V163Room::Read(_)))
        .chain((0..files.len()).filter(|&i| !matches!(files[i].room, V163Room::Read(_))));
    for i in reads_first {
        let file = files[i];
        if file.path.is_some() {
            continue;
        }
        let wanted = v163_wanted(file);
        let free = |path: &String| !taken.iter().any(|theirs| v163_overlap(path, theirs));
        let path = std::iter::once(wanted.clone())
            .chain((2..).flat_map(|n| v163_numbered(&wanted, n)))
            .find(free)
            .expect("a numbered path is free in the end");
        taken.push(path.clone());
        given[i] = Some(path);
    }
    given
}

/// The path a file is given where nothing is in its way.
fn v163_wanted(file: &V163File) -> String {
    let named = |ext: &str| {
        let name = file.name.trim().replace(['/', '\\'], "_");
        let name = if ext.is_empty() && matches!(name.as_str(), "" | "." | "..") { "_".to_string() } else { name };
        format!("{name}{ext}")
    };
    match &file.room {
        V163Room::Value => named(V163_TEXT_EXT),
        V163Room::FileIn => named(""),
        V163Room::FileOut(ext) => named(ext.as_str()),
        V163Room::Read(path) => {
            let parts = v163_parts(path);
            if parts.is_empty() { named("") } else { parts.join("/") }
        }
    }
}

/// The names a path inside the room goes through, `.` read past.
fn v163_parts(path: &str) -> Vec<String> {
    Path::new(path)
        .components()
        .filter_map(|part| match part {
            std::path::Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

/// `path` numbered `n`: `-n` before the extension of its file, and then, where it is in a folder, `-n`
/// after its first folder.
fn v163_numbered(path: &str, n: u32) -> Vec<String> {
    let mut parts = v163_parts(path);
    let Some(last) = parts.last().cloned() else { return Vec::new() };
    let (stem, ext) = match last.rfind('.') {
        Some(dot) if dot > 0 => last.split_at(dot),
        _ => (last.as_str(), ""),
    };
    let mut numbered = parts.clone();
    *numbered.last_mut().expect("a file") = format!("{stem}-{n}{ext}");
    let mut out = vec![numbered.join("/")];
    if parts.len() > 1 {
        parts[0] = format!("{}-{n}", parts[0]);
        out.push(parts.join("/"));
    }
    out
}

/// **Whether two paths inside the room overlap**, as a save asks it (`ops::automation::room_paths_overlap`),
/// frozen: the same file whatever its upper and lower case, or one sitting where the other makes a
/// folder.
fn v163_overlap(a: &str, b: &str) -> bool {
    let lower = |path: &str| -> Vec<String> { v163_parts(path).into_iter().map(|p| p.to_lowercase()).collect() };
    let (a, b) = (lower(a), lower(b));
    let shorter = a.len().min(b.len());
    a[..shorter] == b[..shorter]
}

/// The three outputs v160 gives every error way out, as `automation_port.fills` and the name each is
/// declared under — frozen text, like every step's.
const V160_FILLS: [(&str, &str); 3] = [("kind", "種類"), ("reason", "理由"), ("time", "時刻")];

/// What v160 adds to the name of a person's output that stood on an error way out under a name it
/// gives one of its own.
const V160_RENAMED: &str = "（利用者）";

/// v160: `automation_port.fills`, and **the three outputs Amenbo fills on every error way out**
/// (`AMB-D-1234`): the kind of failure, why, and the time it can be tried again from — on the live rows
/// and in each saved version of an action.
///
/// **A saved version is given the rows the action holds**, under the same ids and stamps, where the
/// error way out is still there: a version and the rows it was saved from are compared as JSON
/// (`ops::automation::action_unsaved`), so an action nobody touched since its last save stays saved. An
/// error way out a version holds that is gone from the rows is given new ids, past every id issued —
/// an id is never issued twice, so the mark is moved past them as v30 moves it.
///
/// **A person's output under one of the three names is renamed** with [`V160_RENAMED`] after it, on the
/// rows and in the versions alike, its id and stamps kept: the run finds Amenbo's by `fills`, but two
/// outputs of one name on one way out would leave a script's `output.json` naming either.
///
/// Added only where missing, v68's guard and for v53's reason; an error way out that already carries
/// the three is left as it is. A store with no automation adds the column and writes nothing.
fn give_each_error_way_out_its_failure_outputs(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_port")?.iter().any(|c| c == "fills") {
        tx.execute_batch(
            "ALTER TABLE automation_port ADD COLUMN fills TEXT CHECK(fills IN ('kind', 'reason', 'time'));",
        )?;
    }
    let now = crate::time::Timestamp::now().to_rfc3339_z();
    let present: i64 = tx.query_row("SELECT COALESCE(MAX(id), 0) FROM automation_port", [], |r| r.get(0))?;
    let issued: i64 = tx
        .query_row("SELECT seq FROM sqlite_sequence WHERE name = 'automation_port'", [], |r| r.get(0))
        .optional()?
        .unwrap_or(0);
    let mut next_id = present.max(issued) + 1;

    let errors: Vec<i64> = {
        let mut stmt = tx.prepare("SELECT id FROM automation_exit WHERE name = '*' ORDER BY id")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for exit in errors {
        let carried: i64 = tx.query_row(
            "SELECT COUNT(*) FROM automation_port WHERE owner_kind = 'exit' AND owner_id = ?1 AND fills IS NOT NULL",
            [exit],
            |r| r.get(0),
        )?;
        if carried > 0 {
            continue;
        }
        for (_, name) in V160_FILLS {
            tx.execute(
                "UPDATE automation_port SET name = name || ?3 \
                 WHERE owner_kind = 'exit' AND owner_id = ?1 AND direction = 'out' AND name = ?2",
                rusqlite::params![exit, name, V160_RENAMED],
            )?;
        }
        let mut last_key: Option<String> = tx.query_row(
            "SELECT MAX(order_key) FROM automation_port WHERE owner_kind = 'exit' AND owner_id = ?1 AND direction = 'out'",
            [exit],
            |r| r.get(0),
        )?;
        for (fills, name) in V160_FILLS {
            let order_key = crate::order::legacy::key_between(last_key.as_deref(), None);
            tx.execute(
                "INSERT INTO automation_port (id, owner_kind, owner_id, direction, name, kind, required, \
                     order_key, place_at, ext, fills, created_at, updated_at) \
                 VALUES (?1, 'exit', ?2, 'out', ?3, 'value', 0, ?4, NULL, NULL, ?5, ?6, ?6)",
                rusqlite::params![next_id, exit, name, order_key, fills, now],
            )?;
            next_id += 1;
            last_key = Some(order_key);
        }
    }

    let versions: Vec<(i64, String, String)> = {
        let mut stmt = tx.prepare("SELECT id, exits, ports FROM automation_action_version ORDER BY id")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (version_id, exits, ports) in versions {
        let Ok(exits) = serde_json::from_str::<Vec<serde_json::Value>>(&exits) else { continue };
        let Ok(ports) = serde_json::from_str::<Vec<serde_json::Value>>(&ports) else { continue };
        let Some(ports) = v160_version_ports(tx, &exits, ports, &mut next_id)? else { continue };
        tx.execute(
            "UPDATE automation_action_version SET ports = ?1 WHERE id = ?2",
            rusqlite::params![serde_json::Value::Array(ports).to_string(), version_id],
        )?;
    }

    // An id given out in a version alone is never issued again.
    let moved = tx.execute(
        "UPDATE sqlite_sequence SET seq = ?1 WHERE name = 'automation_port' AND seq < ?1",
        [next_id - 1],
    )?;
    if moved == 0 && next_id - 1 > 0 {
        tx.execute(
            "INSERT INTO sqlite_sequence (name, seq) SELECT 'automation_port', ?1 \
             WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name = 'automation_port')",
            [next_id - 1],
        )?;
    }
    Ok(())
}

/// **One saved version's ports, with the three outputs v160 gives each of its error ways out** — `None`
/// where it holds nothing to change. The ports come back in the order the rows are read in
/// (`ops::automation::ActionDef::live`): the inputs as they stood, then each way out's outputs in the
/// order of `exits`, the three last on each error way out.
fn v160_version_ports(
    tx: &Transaction<'_>,
    exits: &[serde_json::Value],
    mut ports: Vec<serde_json::Value>,
    next_id: &mut i64,
) -> Result<Option<Vec<serde_json::Value>>> {
    let on = |p: &serde_json::Value, exit: i64| p["owner_kind"] == "exit" && p["owner_id"].as_i64() == Some(exit);
    let errors: Vec<i64> =
        exits.iter().filter(|x| x["name"] == "*").filter_map(|x| x["id"].as_i64()).collect();
    let mut added: BTreeMap<i64, Vec<serde_json::Value>> = BTreeMap::new();
    for &exit in &errors {
        if ports.iter().any(|p| on(p, exit) && p.get("fills").is_some_and(|f| !f.is_null())) {
            continue;
        }
        for port in ports.iter_mut().filter(|p| on(p, exit) && p["direction"] == "out") {
            let renamed = match port["name"].as_str() {
                Some(name) if V160_FILLS.iter().any(|(_, kept)| *kept == name) => format!("{name}{V160_RENAMED}"),
                _ => continue,
            };
            port["name"] = serde_json::Value::from(renamed);
        }
        let mut last_key: Option<String> = ports
            .iter()
            .filter(|p| on(p, exit) && p["direction"] == "out")
            .filter_map(|p| p["order_key"].as_str().map(str::to_string))
            .max();
        let mut three = Vec::new();
        for (fills, name) in V160_FILLS {
            let live: Option<(i64, String, String, String)> = tx
                .query_row(
                    "SELECT id, order_key, created_at, updated_at FROM automation_port \
                     WHERE owner_kind = 'exit' AND owner_id = ?1 AND fills = ?2",
                    rusqlite::params![exit, fills],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let (id, order_key, created_at, updated_at) = match live {
                Some(row) => row,
                None => {
                    let id = *next_id;
                    *next_id += 1;
                    let at = crate::time::Timestamp::now().to_rfc3339_z();
                    (id, crate::order::legacy::key_between(last_key.as_deref(), None), at.clone(), at)
                }
            };
            last_key = Some(order_key.clone());
            three.push(serde_json::json!({
                "id": id,
                "owner_kind": "exit",
                "owner_id": exit,
                "direction": "out",
                "name": name,
                "kind": "value",
                "required": false,
                "order_key": order_key,
                "fills": fills,
                "created_at": created_at,
                "updated_at": updated_at,
            }));
        }
        added.insert(exit, three);
    }
    if added.is_empty() {
        return Ok(None);
    }
    let exit_ids: Vec<i64> = exits.iter().filter_map(|x| x["id"].as_i64()).collect();
    let mut sorted: Vec<serde_json::Value> =
        ports.iter().filter(|p| p["owner_kind"] != "exit").cloned().collect();
    for &exit in &exit_ids {
        sorted.extend(ports.iter().filter(|p| on(p, exit)).cloned());
        sorted.extend(added.remove(&exit).unwrap_or_default());
    }
    sorted.extend(
        ports.iter().filter(|p| p["owner_kind"] == "exit" && !p["owner_id"].as_i64().is_some_and(|o| exit_ids.contains(&o))).cloned(),
    );
    Ok(Some(sorted))
}

/// v159: `automation_step_mcp`, the MCP servers a clean-room step is handed, and
/// `automation_action_version.mcp`, the same rows as each saved version holds them. No step has a
/// server, and every version already saved holds `[]`.
///
/// **Appended only where missing**, v68's guard and for v53's reason. `automation_run_def` is not given
/// it: nothing writes or reads that table's rows any more (`AMB-D-1219`).
fn hand_a_step_mcp_servers(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    tx.execute_batch(AUTOMATION_STEP_MCP_TABLE)?;
    if !column_names(tx, "automation_action_version")?.iter().any(|c| c == "mcp") {
        tx.execute_batch("ALTER TABLE automation_action_version ADD COLUMN mcp TEXT NOT NULL DEFAULT '';")?;
    }
    tx.execute_batch("UPDATE automation_action_version SET mcp = '[]' WHERE mcp = '';")?;
    Ok(())
}

/// The table v159 lays down — frozen text, like every step's.
const AUTOMATION_STEP_MCP_TABLE: &str = r"
CREATE TABLE IF NOT EXISTS automation_step_mcp (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    step_id BIGINT NOT NULL DEFAULT 0,
    name TEXT NOT NULL DEFAULT '',
    command TEXT NOT NULL DEFAULT '',
    args TEXT NOT NULL DEFAULT '',
    tools TEXT NOT NULL DEFAULT '',
    order_key TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
";

/// v158: `automation_run_step.room`, where a clean-room step's room is. Every execution already there
/// holds `''`.
///
/// **Only where it is not there yet.** A store whose table was created in the live shape already has it.
fn let_a_step_keep_its_room(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_run_step")?.iter().any(|c| c == "room") {
        tx.execute_batch("ALTER TABLE automation_run_step ADD COLUMN room TEXT NOT NULL DEFAULT '';")?;
    }
    Ok(())
}

/// v157: `automation_run_step.placed`, the files a clean-room step was handed in its room. Every
/// execution already there holds `''`.
///
/// **Only where it is not there yet.** A store whose table was created in the live shape already has it.
fn let_a_step_keep_what_was_placed(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_run_step")?.iter().any(|c| c == "placed") {
        tx.execute_batch("ALTER TABLE automation_run_step ADD COLUMN placed TEXT NOT NULL DEFAULT '';")?;
    }
    Ok(())
}

/// v156: `automation_step_file`, the files a step is handed to read, `automation_action_version.files`,
/// the same rows as each saved version holds them, and `automation_port.place_at` and `ext`, where the
/// file a file output carries is put back and what it is named with. No step has a file, every version
/// already saved holds `[]`, and no output says where its file goes.
///
/// **Appended only where missing**, v68's guard and for v53's reason. `automation_run_def` is not given
/// them: nothing writes or reads that table's rows any more (`AMB-D-1219`).
fn hand_a_step_files_to_read(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    tx.execute_batch(AUTOMATION_STEP_FILE_TABLE)?;
    if !column_names(tx, "automation_action_version")?.iter().any(|c| c == "files") {
        tx.execute_batch("ALTER TABLE automation_action_version ADD COLUMN files TEXT NOT NULL DEFAULT '';")?;
    }
    tx.execute_batch("UPDATE automation_action_version SET files = '[]' WHERE files = '';")?;
    let columns = column_names(tx, "automation_port")?;
    if !columns.iter().any(|c| c == "place_at") {
        tx.execute_batch("ALTER TABLE automation_port ADD COLUMN place_at TEXT;")?;
    }
    if !columns.iter().any(|c| c == "ext") {
        tx.execute_batch("ALTER TABLE automation_port ADD COLUMN ext TEXT;")?;
    }
    Ok(())
}

/// The table v156 lays down — frozen text, like every step's.
const AUTOMATION_STEP_FILE_TABLE: &str = r"
CREATE TABLE IF NOT EXISTS automation_step_file (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    step_id BIGINT NOT NULL DEFAULT 0,
    name TEXT NOT NULL DEFAULT '',
    path TEXT NOT NULL DEFAULT '',
    optional BOOLEAN NOT NULL DEFAULT 0 CHECK(optional IN (0, 1)),
    order_key TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
";

/// v155: `automation_action_step.clean_room` — whether an agent step is run in a clean room
/// (`AMB-D-1227`). Every step already there is off.
///
/// **Appended only where missing**, v68's guard and for v53's reason. `automation_run_def` is not given
/// it: nothing writes or reads that table's rows any more (`AMB-D-1219`).
fn let_a_step_run_in_a_clean_room(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_action_step")?.iter().any(|c| c == "clean_room") {
        tx.execute_batch(
            "ALTER TABLE automation_action_step ADD COLUMN clean_room BOOLEAN NOT NULL DEFAULT 0 \
                 CHECK(clean_room IN (0, 1));",
        )?;
    }
    Ok(())
}

/// v154: `automation_run.automation_version` and `default_agent`, and `automation_run_step`'s
/// `automation_version`, `placement_id` and `step_id` in place of `run_def_id` (`AMB-D-1219`).
///
/// - **Each step execution names what its copy names**: the copy's saved version, its placement and its
///   step. A copy taken from a draft named no version, and its executions name none.
/// - **A run that is not over, a failure nobody has seen yet, and a run that still keeps a step
///   execution** are given the version of the last copy they took, and the default agent that copy was
///   read with ([`default_agent_copied`]). Those are the runs whose steps are still read from the store.
///   A run that is over and keeps none is given neither: what it ran is in the run log.
/// - **The copies stay.** Nothing reads them from here on. They went a few at a time as runs ended, and
///   v166 dropped the table once they had gone: deleted here, every one would go to the change feed at
///   once (`AMB-D-1166`).
/// - **`run_def_id` loses its `REFERENCES` before it is dropped**, v91's procedure: SQLite drops no
///   column a foreign key is declared on, and the table cannot be rebuilt — `automation_run_value`,
///   `task` and `task_comment` reference it.
/// - **Each column is appended only where it is missing, and `run_def_id` read and dropped only where it
///   is there**, v68's guard and v80's: a store raised from before the automation tables were created has
///   them created in the live shape.
fn point_each_run_at_its_version(ctx: &Ctx<'_>) -> Result<()> {
    /// The declaration `automation_run_step.run_def_id` carries up to v153, and the one it is loosened
    /// to before it goes — frozen text, like every step's.
    const BY_COPY: &str = "run_def_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_run_def(id) ON DELETE RESTRICT \
                           ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED";
    const LOOSE: &str = "run_def_id BIGINT NOT NULL DEFAULT 0";

    let tx = ctx.tx;
    let runs = column_names(tx, "automation_run")?;
    for (column, decl) in [("automation_version", "BIGINT"), ("default_agent", "TEXT")] {
        if !runs.iter().any(|c| c == column) {
            tx.execute_batch(&format!("ALTER TABLE automation_run ADD COLUMN {column} {decl};"))?;
        }
    }
    let steps = column_names(tx, "automation_run_step")?;
    for column in ["automation_version", "placement_id", "step_id"] {
        if !steps.iter().any(|c| c == column) {
            tx.execute_batch(&format!("ALTER TABLE automation_run_step ADD COLUMN {column} BIGINT;"))?;
        }
    }
    if !steps.iter().any(|c| c == "run_def_id") {
        return Ok(());
    }

    tx.execute_batch(
        "UPDATE automation_run_step
            SET automation_version = (SELECT d.automation_version FROM automation_run_def d WHERE d.id = automation_run_step.run_def_id),
                placement_id = (SELECT d.placement_id FROM automation_run_def d WHERE d.id = automation_run_step.run_def_id),
                step_id = (SELECT d.step_id FROM automation_run_def d WHERE d.id = automation_run_step.run_def_id);",
    )?;

    let mut to_point: Vec<(i64, i64)> = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT r.id, r.automation_id FROM automation_run r
              WHERE r.status IN ('running', 'paused')
                 OR (r.status = 'failed' AND r.acknowledged_at IS NULL)
                 OR EXISTS (SELECT 1 FROM automation_run_step s WHERE s.run_id = r.id)
              ORDER BY r.id",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        for row in rows {
            to_point.push(row?);
        }
    }
    // What each saved version chose for itself — read once per version, as many runs share one.
    let mut chosen: BTreeMap<(i64, i64), Chosen> = BTreeMap::new();
    for (run_id, automation_id) in to_point {
        let version: Option<i64> = tx
            .query_row(
                "SELECT automation_version FROM automation_run_def WHERE run_id = ?1 ORDER BY id DESC LIMIT 1",
                [run_id],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        let Some(version) = version else { continue };
        if let std::collections::btree_map::Entry::Vacant(e) =
            chosen.entry((automation_id, version))
        {
            e.insert(chosen_in(tx, automation_id, version)?);
        }
        let mut copied: Vec<(Option<i64>, Option<i64>, String)> = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT placement_id, step_id, agent FROM automation_run_def
                  WHERE run_id = ?1 AND automation_version = ?2 AND agent <> '' ORDER BY id",
            )?;
            let rows = stmt.query_map(rusqlite::params![run_id, version], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            for row in rows {
                copied.push(row?);
            }
        }
        let agent = default_agent_copied(&copied, &chosen[&(automation_id, version)]);
        tx.execute(
            "UPDATE automation_run SET automation_version = ?1, default_agent = ?2 WHERE id = ?3",
            rusqlite::params![version, agent, run_id],
        )?;
    }

    let keyed: i64 = tx.query_row(
        "SELECT COUNT(*) FROM pragma_foreign_key_list('automation_run_step') WHERE \"from\" = 'run_def_id'",
        [],
        |r| r.get(0),
    )?;
    if keyed > 0 {
        let declared: String = tx.query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'automation_run_step'",
            [],
            |r| r.get(0),
        )?;
        let Some(at) = declared.find(BY_COPY) else {
            return Err(super::StoreEngineError::UnrecognisedDdl { table: "automation_run_step", expected: BY_COPY });
        };
        let loosened = format!("{}{LOOSE}{}", &declared[..at], &declared[at + BY_COPY.len()..]);
        let before = column_names(tx, "automation_run_step")?;
        tx.execute_batch("PRAGMA writable_schema = ON;")?;
        let wrote = tx.execute(
            "UPDATE sqlite_master SET sql = ?1 WHERE type = 'table' AND name = 'automation_run_step'",
            [&loosened],
        );
        // `RESET` both shuts the door and drops the connection's parsed schema, so the `DROP COLUMN`
        // below reads the declaration this left.
        tx.execute_batch("PRAGMA writable_schema = RESET;")?;
        wrote?;
        if column_names(tx, "automation_run_step")? != before {
            return Err(super::StoreEngineError::UnrecognisedDdl { table: "automation_run_step", expected: BY_COPY });
        }
    }
    tx.execute_batch("ALTER TABLE automation_run_step DROP COLUMN run_def_id;")?;
    Ok(())
}

/// What one saved version chose for its steps itself, read for v154: the (placement, step) pairs a
/// choice names an agent for, and the agents its roles fall back to.
#[derive(Default)]
struct Chosen {
    steps: BTreeSet<(i64, i64)>,
    by_roles: BTreeSet<String>,
}

/// The choices version `version` of automation `automation_id` holds ([`Chosen`]) — none where the row is
/// gone or its JSON does not read.
fn chosen_in(tx: &Transaction<'_>, automation_id: i64, version: i64) -> Result<Chosen> {
    let row: Option<(String, String)> = tx
        .query_row(
            "SELECT placement_steps, roles FROM automation_version WHERE automation_id = ?1 AND version = ?2",
            [automation_id, version],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((steps, roles)) = row else { return Ok(Chosen::default()) };
    let steps: Vec<serde_json::Value> = serde_json::from_str(&steps).unwrap_or_default();
    let roles: Vec<serde_json::Value> = serde_json::from_str(&roles).unwrap_or_default();
    Ok(Chosen {
        steps: steps
            .iter()
            .filter(|s| s["agent"].as_str().is_some_and(|a| !a.is_empty()))
            .filter_map(|s| Some((s["placement_id"].as_i64()?, s["step_id"].as_i64()?)))
            .collect(),
        by_roles: roles.iter().filter_map(|r| r["agent"].as_str()).map(str::to_string).collect(),
    })
}

/// **The default agent a run's last copy was read with**, as v154 recovers it from `copied` — that copy's
/// (placement, step, agent), the agent never empty. A step chose its agent where it was placed, else
/// fell back to its role's, else to Amenbo's own default; the copy kept only the agent it ended up
/// with. So the steps no choice of their own names ([`Chosen::steps`]) are what fell back, and of those,
/// one whose agent is no role's fell back to the default. The agent most of them name is taken, and
/// where every one names a role's, the agent most of the steps that fell back name — the default may be
/// that agent too, and nothing reads it otherwise. `None` where no step fell back: nothing reads the
/// default, and the version reads the same without one.
fn default_agent_copied(copied: &[(Option<i64>, Option<i64>, String)], chosen: &Chosen) -> Option<String> {
    let fell_back: Vec<&str> = copied
        .iter()
        .filter(|(placement, step, _)| match (placement, step) {
            (Some(placement), Some(step)) => !chosen.steps.contains(&(*placement, *step)),
            _ => true,
        })
        .map(|(_, _, agent)| agent.as_str())
        .collect();
    let by_default: Vec<&str> = fell_back.iter().copied().filter(|agent| !chosen.by_roles.contains(*agent)).collect();
    let pool = if by_default.is_empty() { &fell_back } else { &by_default };
    let mut counted: BTreeMap<&str, usize> = BTreeMap::new();
    for agent in pool.iter() {
        *counted.entry(*agent).or_default() += 1;
    }
    let most = counted.values().copied().max()?;
    counted.into_iter().find(|(_, n)| *n == most).map(|(agent, _)| agent.to_string())
}

/// v148's statements, but for the index on `automation_run_step.run_def_id` — frozen text, like every
/// step's ([`let_go_of_what_ended_runs_kept`]).
const LET_GO_OF_WHAT_ENDED_RUNS_KEPT: &str =
    "CREATE INDEX v148_run_value_by_step ON automation_run_value(run_step_id);
             CREATE INDEX v148_run_value_by_from_step ON automation_run_value(from_run_step_id);
             CREATE INDEX v148_run_value_by_attachment ON automation_run_value(attachment_id);
             CREATE INDEX v148_task_by_run_step ON task(made_in_run_step_id);
             CREATE INDEX v148_task_comment_by_run_step ON task_comment(automation_run_step_id);
             UPDATE automation_run_value
                SET from_run_step_id = NULL,
                    attachment_id = CASE WHEN kind = 'file' THEN NULL ELSE attachment_id END
              WHERE from_run_step_id IN (SELECT s.id FROM automation_run_step s JOIN automation_run r ON r.id = s.run_id
                                          WHERE r.status IN ('completed', 'failed', 'canceled'))
                AND run_step_id NOT IN (SELECT s.id FROM automation_run_step s JOIN automation_run r ON r.id = s.run_id
                                         WHERE r.status IN ('completed', 'failed', 'canceled'));
             DELETE FROM automation_run_value
              WHERE run_step_id IN (SELECT s.id FROM automation_run_step s JOIN automation_run r ON r.id = s.run_id
                                     WHERE r.status IN ('completed', 'failed', 'canceled'));
             DELETE FROM search_doc
              WHERE owner_kind = 'attachment'
                AND owner_id IN (SELECT a.id FROM attachment a
                                  WHERE a.target_type = 'automation_run_step'
                                    AND a.target_id IN (SELECT s.id FROM automation_run_step s JOIN automation_run r ON r.id = s.run_id
                                                         WHERE r.status IN ('completed', 'failed', 'canceled')));
             DELETE FROM attachment
              WHERE target_type = 'automation_run_step'
                AND target_id IN (SELECT s.id FROM automation_run_step s JOIN automation_run r ON r.id = s.run_id
                                   WHERE r.status IN ('completed', 'failed', 'canceled'));
             UPDATE task SET made_in_run_step_id = NULL
              WHERE made_in_run_step_id IN (SELECT s.id FROM automation_run_step s JOIN automation_run r ON r.id = s.run_id
                                             WHERE r.status IN ('completed', 'failed', 'canceled'));
             UPDATE task_comment SET automation_run_step_id = NULL
              WHERE automation_run_step_id IN (SELECT s.id FROM automation_run_step s JOIN automation_run r ON r.id = s.run_id
                                                WHERE r.status IN ('completed', 'failed', 'canceled'));
             DELETE FROM automation_run_step
              WHERE run_id IN (SELECT id FROM automation_run WHERE status IN ('completed', 'failed', 'canceled'));
             DELETE FROM automation_run_def
              WHERE run_id IN (SELECT id FROM automation_run WHERE status IN ('completed', 'failed', 'canceled'));
             DROP INDEX v148_run_value_by_step;
             DROP INDEX v148_run_value_by_from_step;
             DROP INDEX v148_run_value_by_attachment;
             DROP INDEX v148_task_by_run_step;
             DROP INDEX v148_task_comment_by_run_step;";

/// v148: let go of what an ended run kept of its steps ([`LET_GO_OF_WHAT_ENDED_RUNS_KEPT`]), with an
/// index on `automation_run_step.run_def_id` for the step's length where that column is there. A store
/// raised from before the automation tables were created has `automation_run_step` created in the live
/// shape, with no such column since v154, and nothing in it to let go.
fn let_go_of_what_ended_runs_kept(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let by_def = column_names(tx, "automation_run_step")?.iter().any(|c| c == "run_def_id");
    if by_def {
        tx.execute_batch("CREATE INDEX v148_run_step_by_def ON automation_run_step(run_def_id);")?;
    }
    tx.execute_batch(LET_GO_OF_WHAT_ENDED_RUNS_KEPT)?;
    if by_def {
        tx.execute_batch("DROP INDEX v148_run_step_by_def;")?;
    }
    Ok(())
}

/// v129: `automation_role.take_order`, the order a role takes its tasks in, `priority` on every row
/// already there — the order the built-in that takes a task listed them in when nobody chose one.
///
/// **The roles a saved version holds are given the same `priority`**, as v123 gave them their headcount:
/// a draft is told apart from its newest version by comparing the two as JSON
/// (`ops::automation::unsaved`), and a role read back with an order next to one saved without would make
/// every automation look changed. A version that holds no role (`[]`) is not touched.
///
/// **Only the automation tables are read and written.** A store with no automation adds the column to an
/// empty table and writes nothing. Added only where it is not there yet, v68's guard and for v53's reason.
fn give_each_role_a_take_order(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_role")?.iter().any(|c| c == "take_order") {
        tx.execute_batch("ALTER TABLE automation_role ADD COLUMN take_order TEXT NOT NULL DEFAULT 'priority';")?;
    }

    let mut versions: Vec<(i64, String)> = Vec::new();
    {
        let mut stmt = tx.prepare("SELECT id, roles FROM automation_version WHERE roles NOT IN ('', '[]')")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        for row in rows {
            versions.push(row?);
        }
    }
    for (version_id, roles) in versions {
        let Ok(mut roles) = serde_json::from_str::<Vec<serde_json::Value>>(&roles) else { continue };
        let mut changed = false;
        for role in roles.iter_mut() {
            let Some(map) = role.as_object_mut() else { continue };
            if !map.contains_key("take_order") {
                map.insert("take_order".to_string(), serde_json::Value::from("priority"));
                changed = true;
            }
        }
        if changed {
            tx.execute(
                "UPDATE automation_version SET roles = ?1 WHERE id = ?2",
                rusqlite::params![serde_json::Value::Array(roles).to_string(), version_id],
            )?;
        }
    }
    Ok(())
}

/// v131: `automation_launch_role.held` — a role a person stopped taking tasks for one launch, apart from
/// its headcount.
///
/// **Appended only where it is missing**, v68's guard and for v53's reason. A store with no automation
/// adds the column to an empty table and writes nothing.
fn give_each_launch_role_a_hold(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_launch_role")?.iter().any(|c| c == "held") {
        tx.execute_batch(
            "ALTER TABLE automation_launch_role ADD COLUMN held BOOLEAN NOT NULL DEFAULT 0 CHECK(held IN (0, 1));",
        )?;
    }
    Ok(())
}

/// v132: **an automation has no start of its own** (`AMB-D-1123`) — each role starts its round where it
/// says, and nothing else names where a run starts. `automation.entry_placement_id`,
/// `automation_version.entry_placement_id` and `automation_run_def.entry` go.
///
/// **Where no role of an automation names a start, the entry is carried onto its first role** — the
/// role defined first — as long as the entry is the built-in that takes a task, the one start a role may
/// have. The draft's roles take the draft's entry and the newest saved version's take its own, as v127
/// reads them, and no `updated_at` is moved, so a draft that read as its newest version still does
/// (`ops::automation::unsaved`). Any other entry is let go: a role starting there is refused at launch.
///
/// **`automation.entry_placement_id` loses its `REFERENCES` before it is dropped**, by v91's procedure:
/// SQLite does not drop a column a foreign key names, and `automation` is referenced by too many tables
/// to be rebuilt. The other two are plain columns and are dropped as they are.
///
/// **Only the automation tables are read and written.** A store with no automation drops three columns
/// of empty tables and writes no row. Each is dropped only where it is there, v68's guard and for v53's
/// reason.
fn take_the_entry_off_the_automation(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if column_names(tx, "automation")?.iter().any(|c| c == "entry_placement_id") {
        carry_the_entry_onto_the_first_role(tx)?;
        loosen_the_entry(ctx)?;
        tx.execute_batch("ALTER TABLE automation DROP COLUMN entry_placement_id;")?;
    }
    if column_names(tx, "automation_version")?.iter().any(|c| c == "entry_placement_id") {
        tx.execute_batch("ALTER TABLE automation_version DROP COLUMN entry_placement_id;")?;
    }
    if column_names(tx, "automation_run_def")?.iter().any(|c| c == "entry") {
        tx.execute_batch("ALTER TABLE automation_run_def DROP COLUMN entry;")?;
    }
    Ok(())
}

/// The key of the built-in that takes a task, as it stood at v132.
const V132_TAKE_TASK: &str = "take_task";

/// [`take_the_entry_off_the_automation`]'s carrying: the entry onto the first role, in the draft and in
/// the newest saved version, where no role names a start and the entry takes a task.
fn carry_the_entry_onto_the_first_role(tx: &Transaction<'_>) -> Result<()> {
    let mut drafts: Vec<(i64, i64)> = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT a.id, a.entry_placement_id FROM automation a \
             JOIN automation_placement p ON p.id = a.entry_placement_id \
             JOIN automation_action x ON x.id = p.action_id \
             WHERE x.builtin = ?1 \
               AND NOT EXISTS (SELECT 1 FROM automation_role r \
                               WHERE r.automation_id = a.id AND r.entry_placement_id IS NOT NULL)",
        )?;
        let rows = stmt.query_map([V132_TAKE_TASK], |r| Ok((r.get(0)?, r.get(1)?)))?;
        for row in rows {
            drafts.push(row?);
        }
    }
    for (automation_id, entry) in drafts {
        tx.execute(
            "UPDATE automation_role SET entry_placement_id = ?1 WHERE id = \
               (SELECT id FROM automation_role WHERE automation_id = ?2 ORDER BY order_key, id LIMIT 1)",
            rusqlite::params![entry, automation_id],
        )?;
    }

    let mut versions: Vec<(i64, i64, String, String)> = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT v.id, v.entry_placement_id, v.placements, v.roles FROM automation_version v \
             WHERE v.entry_placement_id IS NOT NULL AND v.roles NOT IN ('', '[]') \
               AND v.version = (SELECT MAX(w.version) FROM automation_version w \
                                WHERE w.automation_id = v.automation_id)",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        for row in rows {
            versions.push(row?);
        }
    }
    for (version_id, entry, placements, roles) in versions {
        let Ok(placements) = serde_json::from_str::<Vec<serde_json::Value>>(&placements) else { continue };
        let Some(action_id) =
            placements.iter().find(|p| p["id"].as_i64() == Some(entry)).and_then(|p| p["action_id"].as_i64())
        else {
            continue;
        };
        let builtin: Option<String> = tx
            .query_row("SELECT builtin FROM automation_action WHERE id = ?1", [action_id], |r| r.get(0))
            .optional()?
            .flatten();
        if builtin.as_deref() != Some(V132_TAKE_TASK) {
            continue;
        }
        let Ok(mut roles) = serde_json::from_str::<Vec<serde_json::Value>>(&roles) else { continue };
        if roles.iter().any(|role| !role["entry_placement_id"].is_null()) {
            continue;
        }
        let Some(first) = roles.first_mut().and_then(|role| role.as_object_mut()) else { continue };
        first.insert("entry_placement_id".to_string(), serde_json::Value::from(entry));
        tx.execute(
            "UPDATE automation_version SET roles = ?1 WHERE id = ?2",
            rusqlite::params![serde_json::Value::Array(roles).to_string(), version_id],
        )?;
    }
    Ok(())
}

/// Rewrite `automation.entry_placement_id` as a plain column, so that it can be dropped — v91's
/// procedure, copied rather than called, and checked the same way: the declaration must carry the
/// clause [`AUTOMATION_ENTRY_PLACEMENT`] spells, and the column list must read the same afterwards. A
/// column with no foreign key is left as it is.
fn loosen_the_entry(ctx: &Ctx<'_>) -> Result<()> {
    const PLAIN: &str = "entry_placement_id BIGINT";
    let keyed: i64 = ctx.tx.query_row(
        "SELECT COUNT(*) FROM pragma_foreign_key_list('automation') WHERE \"from\" = 'entry_placement_id'",
        [],
        |r| r.get(0),
    )?;
    if keyed == 0 {
        return Ok(());
    }
    let declared: String = ctx.tx.query_row(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'automation'",
        [],
        |r| r.get(0),
    )?;
    if declared.matches(AUTOMATION_ENTRY_PLACEMENT).count() != 1 {
        return Err(super::StoreEngineError::UnrecognisedDdl {
            table: "automation",
            expected: AUTOMATION_ENTRY_PLACEMENT,
        });
    }
    let loosened = declared.replace(AUTOMATION_ENTRY_PLACEMENT, PLAIN);

    let before = column_names(ctx.tx, "automation")?;
    ctx.tx.execute_batch("PRAGMA writable_schema = ON;")?;
    let wrote = ctx.tx.execute(
        "UPDATE sqlite_master SET sql = ?1 WHERE type = 'table' AND name = 'automation'",
        [loosened.as_str()],
    );
    // `RESET` both shuts the door and drops the connection's parsed schema, so the `DROP COLUMN` after
    // this reads the declaration this left.
    ctx.tx.execute_batch("PRAGMA writable_schema = RESET;")?;
    wrote?;
    if column_names(ctx.tx, "automation")? != before {
        return Err(super::StoreEngineError::UnrecognisedDdl {
            table: "automation",
            expected: AUTOMATION_ENTRY_PLACEMENT,
        });
    }
    Ok(())
}

/// v133: `automation_run_task.seat`, the seat a failed round failed in.
///
/// **Appended only where it is missing**, v68's guard and for v53's reason. The column may be added by
/// `ALTER TABLE` because it has no default but NULL.
fn let_a_round_name_its_seat(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_run_task")?.iter().any(|c| c == "seat") {
        tx.execute_batch("ALTER TABLE automation_run_task ADD COLUMN seat BIGINT;")?;
    }
    Ok(())
}

/// v134: **a role v127 started one placement too far on is started on the built-in that takes a task
/// again** (`AMB-D-1123`, `AMB-D-1132`). v127 started the role it gave an automation where the line out
/// of its entry's [`V127_TAKEN`] went, not on the entry; v132 then found a start already named and let
/// the entry go. A store raised to v133 is left with roles that start past the built-in, and a launch
/// refuses them.
///
/// **The start is moved back only where the picture says where it came from**: the role starts on a
/// placement that is not the built-in that takes a task ([`V134_TAKE_TASK`]), and a line by
/// [`V134_TAKEN`] goes there from a placement of the same automation that is. The role is started on
/// that placement — the first such line in the order v127 read them, where there is more than one. A
/// line by any other way out (the one for no task to take among them) is not read, so this reads the
/// same before or after that way out goes. A role that starts on the built-in already, or where no such
/// line goes, is left as it is.
///
/// The draft's roles are read off the draft's lines and the newest saved version's off its own, as v127
/// and v132 read them, and no `updated_at` is moved, so a draft that read as its newest version still
/// does (`ops::automation::unsaved`). An older version is not touched.
///
/// **Only the automation tables are read and written.** A store with no automation writes nothing.
fn take_back_where_a_role_starts(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let mut drafts: Vec<(i64, i64)> = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT r.id, \
               (SELECT e.from_id FROM automation_edge e \
                JOIN automation_exit x ON x.id = e.exit_id \
                JOIN automation_placement p ON p.id = e.from_id \
                JOIN automation_action a ON a.id = p.action_id \
                WHERE e.owner_kind = 'automation' AND e.owner_id = r.automation_id \
                  AND e.to_id = r.entry_placement_id AND e.ends = 'go' AND x.name = ?2 \
                  AND p.automation_id = r.automation_id AND a.builtin = ?1 \
                ORDER BY e.order_key, e.id LIMIT 1) \
             FROM automation_role r \
             JOIN automation_placement s ON s.id = r.entry_placement_id \
             JOIN automation_action sa ON sa.id = s.action_id \
             WHERE sa.builtin IS NOT ?1 \
             ORDER BY r.id",
        )?;
        let rows = stmt.query_map([V134_TAKE_TASK, V134_TAKEN], |r| Ok((r.get(0)?, r.get::<_, Option<i64>>(1)?)))?;
        for row in rows {
            let (role_id, taken_from) = row?;
            if let Some(taken_from) = taken_from {
                drafts.push((role_id, taken_from));
            }
        }
    }
    for (role_id, taken_from) in drafts {
        tx.execute(
            "UPDATE automation_role SET entry_placement_id = ?1 WHERE id = ?2",
            rusqlite::params![taken_from, role_id],
        )?;
    }

    let mut versions: Vec<(i64, String, String, String)> = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT v.id, v.placements, v.edges, v.roles FROM automation_version v \
             WHERE v.roles NOT IN ('', '[]') \
               AND v.version = (SELECT MAX(w.version) FROM automation_version w \
                                WHERE w.automation_id = v.automation_id)",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        for row in rows {
            versions.push(row?);
        }
    }
    for (version_id, placements, edges, roles) in versions {
        let Ok(placements) = serde_json::from_str::<Vec<serde_json::Value>>(&placements) else { continue };
        let Ok(edges) = serde_json::from_str::<Vec<serde_json::Value>>(&edges) else { continue };
        let Ok(mut roles) = serde_json::from_str::<Vec<serde_json::Value>>(&roles) else { continue };
        let mut moved = false;
        for role in &mut roles {
            let Some(start) = role.get("entry_placement_id").and_then(serde_json::Value::as_i64) else { continue };
            if version_placement_takes_a_task(tx, &placements, start)? != Some(false) {
                continue;
            }
            let Some(taken_from) = taken_comes_from_in_version(tx, &placements, &edges, start)? else { continue };
            let Some(role) = role.as_object_mut() else { continue };
            role.insert("entry_placement_id".to_string(), serde_json::Value::from(taken_from));
            moved = true;
        }
        if moved {
            tx.execute(
                "UPDATE automation_version SET roles = ?1 WHERE id = ?2",
                rusqlite::params![serde_json::Value::Array(roles).to_string(), version_id],
            )?;
        }
    }
    Ok(())
}

/// The key of the built-in that takes a task, as it stood at v134.
const V134_TAKE_TASK: &str = "take_task";

/// The name of the way out of the built-in that takes a task which it leaves by once it has taken one,
/// as it stood at v134.
const V134_TAKEN: &str = "着手した";

/// Whether the placement `id` a saved version holds is the built-in that takes a task, read off its
/// action's row — `None` where the version holds no such placement, or its action is gone.
fn version_placement_takes_a_task(
    tx: &Transaction<'_>,
    placements: &[serde_json::Value],
    id: i64,
) -> Result<Option<bool>> {
    let Some(action_id) = placements
        .iter()
        .find(|p| p.get("id").and_then(serde_json::Value::as_i64) == Some(id))
        .and_then(|p| p.get("action_id").and_then(serde_json::Value::as_i64))
    else {
        return Ok(None);
    };
    let builtin: Option<Option<String>> = tx
        .query_row("SELECT builtin FROM automation_action WHERE id = ?1", [action_id], |r| r.get(0))
        .optional()?;
    Ok(builtin.map(|builtin| builtin.as_deref() == Some(V134_TAKE_TASK)))
}

/// The placement of a saved version that takes a task and whose line by [`V134_TAKEN`] goes to `to` —
/// the first such line the version holds, or `None` where none does.
fn taken_comes_from_in_version(
    tx: &Transaction<'_>,
    placements: &[serde_json::Value],
    edges: &[serde_json::Value],
    to: i64,
) -> Result<Option<i64>> {
    for edge in edges {
        let field = |key: &str| edge.get(key).and_then(serde_json::Value::as_i64);
        if field("to_id") != Some(to) || edge.get("ends").and_then(serde_json::Value::as_str) != Some("go") {
            continue;
        }
        let (Some(exit_id), Some(from_id)) = (field("exit_id"), field("from_id")) else { continue };
        let exit: Option<String> = tx
            .query_row("SELECT name FROM automation_exit WHERE id = ?1", [exit_id], |r| r.get(0))
            .optional()?;
        if exit.as_deref() != Some(V134_TAKEN) {
            continue;
        }
        if version_placement_takes_a_task(tx, placements, from_id)? == Some(true) {
            return Ok(Some(from_id));
        }
    }
    Ok(None)
}

/// v135: `automation.waits_for_task_since` is dropped — the wait for a task the whole automation was in
/// (`AMB-D-1126`). A launch standing for an automation that was waiting stays open, and its free seats
/// are filled once a task turns up.
///
/// **Dropped only where it is there**, v68's guard and for v53's reason. It is a plain column, named by
/// no foreign key or index, so it is dropped as it is.
fn take_the_wait_off_the_automation(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if column_names(tx, "automation")?.iter().any(|c| c == "waits_for_task_since") {
        tx.execute_batch("ALTER TABLE automation DROP COLUMN waits_for_task_since;")?;
    }
    Ok(())
}

/// v137: `automation_role.starts_by`, how a role starts its round, `task` on every row already there —
/// the only way a role started until now (`AMB-D-1127`).
///
/// **The roles a saved version holds are given the same `task`**, for v129's reason: a role read back
/// with a way of starting next to one saved without would make every automation look changed. A version
/// that holds no role (`[]`) is not touched.
///
/// **Only the automation tables are read and written.** Added only where it is not there yet, v68's
/// guard and for v53's reason.
fn let_each_role_start_by_a_task(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_role")?.iter().any(|c| c == "starts_by") {
        tx.execute_batch("ALTER TABLE automation_role ADD COLUMN starts_by TEXT NOT NULL DEFAULT 'task';")?;
    }

    let mut versions: Vec<(i64, String)> = Vec::new();
    {
        let mut stmt = tx.prepare("SELECT id, roles FROM automation_version WHERE roles NOT IN ('', '[]')")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        for row in rows {
            versions.push(row?);
        }
    }
    for (version_id, roles) in versions {
        let Ok(mut roles) = serde_json::from_str::<Vec<serde_json::Value>>(&roles) else { continue };
        let mut changed = false;
        for role in roles.iter_mut() {
            let Some(map) = role.as_object_mut() else { continue };
            if !map.contains_key("starts_by") {
                map.insert("starts_by".to_string(), serde_json::Value::from("task"));
                changed = true;
            }
        }
        if changed {
            tx.execute(
                "UPDATE automation_version SET roles = ?1 WHERE id = ?2",
                rusqlite::params![serde_json::Value::Array(roles).to_string(), version_id],
            )?;
        }
    }
    Ok(())
}

/// v138: **the built-in that takes a task loses the setting that chose whether it waits, and the way
/// out it left by when it did not** (`AMB-D-1130`, `AMB-D-1131`). A role whose round starts there always
/// waits for a task now, so nothing is left to choose and nothing ever leaves by that way out.
///
/// What goes, wherever the built-in's own rows hold it — found through the action's `builtin` key, so
/// a person's action that names a setting or a way out the same keeps its own:
///
/// - the way out [`V138_NONE_TO_TAKE`] of the library's action and of its step, with what it hands on,
///   the lines inside the action that join the two, and every wire from either;
/// - the setting [`V138_WHEN_NONE`] the action declares;
/// - on every automation, each line drawn from that way out and each answer a placement of the
///   built-in gave the setting — in the draft and in every saved version alike, so a draft that read
///   as its newest version still does (`ops::automation::unsaved`), and a version read again names no
///   way out that is gone.
///
/// **The action keeps its version** (`AMB-D-1000`): a placement goes on standing on the version it was
/// placed at, now without the setting and the way out, and this build writes its own version beside it
/// for the next placement. **A run's copy is not touched**: one under way never leaves by the way out
/// the code no longer names, and copies the newest saved version afresh where its round starts again;
/// one that has ended still draws what it was run with. No `updated_at` is moved.
///
/// **Only the automation tables are read and written.** A store with no automation writes nothing.
fn take_the_way_out_for_nothing_to_take_off(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let ids = |sql: &str, params: &[&dyn rusqlite::ToSql]| -> Result<Vec<i64>> {
        let mut stmt = tx.prepare(sql)?;
        let rows = stmt.query_map(params, |r| r.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<i64>, _>>()?)
    };
    let actions =
        ids("SELECT id FROM automation_action WHERE builtin = ?1 ORDER BY id", rusqlite::params![V138_TAKE_TASK])?;
    if actions.is_empty() {
        return Ok(());
    }
    // The way out on the action, which the automations' lines hang on, and the one on its step, which
    // the lines inside the action hang on.
    let action_exits = ids(
        "SELECT x.id FROM automation_exit x JOIN automation_action a ON a.id = x.owner_id \
         WHERE x.owner_kind = 'action' AND a.builtin = ?1 AND x.name = ?2 ORDER BY x.id",
        rusqlite::params![V138_TAKE_TASK, V138_NONE_TO_TAKE],
    )?;
    let step_exits = ids(
        "SELECT x.id FROM automation_exit x \
         JOIN automation_action_step s ON s.id = x.owner_id \
         JOIN automation_action a ON a.id = s.action_id \
         WHERE x.owner_kind = 'step' AND a.builtin = ?1 AND x.name = ?2 ORDER BY x.id",
        rusqlite::params![V138_TAKE_TASK, V138_NONE_TO_TAKE],
    )?;
    let placements = ids(
        "SELECT p.id FROM automation_placement p JOIN automation_action a ON a.id = p.action_id \
         WHERE a.builtin = ?1 ORDER BY p.id",
        rusqlite::params![V138_TAKE_TASK],
    )?;
    let gone: Vec<i64> = action_exits.iter().chain(&step_exits).copied().collect();
    let list = |ids: &[i64]| ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    let exits = list(&gone);
    if !gone.is_empty() {
        tx.execute_batch(&format!(
            "DELETE FROM automation_edge WHERE exit_id IN ({exits}) OR exit_to_id IN ({exits});
             DELETE FROM automation_wire WHERE from_exit_id IN ({exits});
             DELETE FROM automation_port WHERE owner_kind = 'exit' AND owner_id IN ({exits});
             DELETE FROM automation_exit WHERE id IN ({exits});"
        ))?;
    }
    tx.execute(
        &format!(
            "DELETE FROM automation_cfg WHERE name = ?1 \
             AND ((owner_kind = 'action' AND owner_id IN ({})) OR (owner_kind = 'placement' AND owner_id IN ({})))",
            list(&actions),
            if placements.is_empty() { "NULL".to_string() } else { list(&placements) },
        ),
        [V138_WHEN_NONE],
    )?;

    let mut versions: Vec<(i64, String, String, String, String)> = Vec::new();
    {
        let mut stmt = tx.prepare("SELECT id, placements, cfgs, edges, wires FROM automation_version ORDER BY id")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
        for row in rows {
            versions.push(row?);
        }
    }
    let field = |row: &serde_json::Value, key: &str| row.get(key).and_then(serde_json::Value::as_i64);
    for (version_id, placed, cfgs, edges, wires) in versions {
        let Ok(placed) = serde_json::from_str::<Vec<serde_json::Value>>(&placed) else { continue };
        let taking: Vec<i64> = placed
            .iter()
            .filter(|p| field(p, "action_id").is_some_and(|a| actions.contains(&a)))
            .filter_map(|p| field(p, "id"))
            .collect();
        let kept = |json: &str, drops: &dyn Fn(&serde_json::Value) -> bool| -> Option<String> {
            let rows = serde_json::from_str::<Vec<serde_json::Value>>(json).ok()?;
            let before = rows.len();
            let rows: Vec<serde_json::Value> = rows.into_iter().filter(|row| !drops(row)).collect();
            (rows.len() != before).then(|| serde_json::Value::Array(rows).to_string())
        };
        let answer = |row: &serde_json::Value| {
            row.get("owner_kind").and_then(serde_json::Value::as_str) == Some("placement")
                && row.get("name").and_then(serde_json::Value::as_str) == Some(V138_WHEN_NONE)
                && field(row, "owner_id").is_some_and(|p| taking.contains(&p))
        };
        let line = |row: &serde_json::Value| {
            field(row, "exit_id").is_some_and(|x| action_exits.contains(&x))
                || field(row, "exit_to_id").is_some_and(|x| action_exits.contains(&x))
        };
        let wire = |row: &serde_json::Value| field(row, "from_exit_id").is_some_and(|x| action_exits.contains(&x));
        let changed = [
            ("cfgs", kept(cfgs.as_str(), &answer)),
            ("edges", kept(edges.as_str(), &line)),
            ("wires", kept(wires.as_str(), &wire)),
        ];
        for (column, now) in changed {
            if let Some(now) = now {
                tx.execute(
                    &format!("UPDATE automation_version SET {column} = ?1 WHERE id = ?2"),
                    rusqlite::params![now, version_id],
                )?;
            }
        }
    }
    Ok(())
}

/// v140: `automation_run.trigger_id`, the trigger that started a run, and
/// `automation_run.incident_task_id`, the task filed where such a run failed (`AMB-D-1128`).
///
/// **Appended only where missing**, v68's guard and for v53's reason. The keys may be added by
/// `ALTER TABLE` because neither column has a default but NULL.
fn let_a_run_name_its_trigger_and_incident(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let columns = column_names(tx, "automation_run")?;
    if !columns.iter().any(|c| c == "trigger_id") {
        tx.execute_batch(
            "ALTER TABLE automation_run ADD COLUMN trigger_id BIGINT REFERENCES automation_trigger(id) \
                 ON DELETE SET NULL ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED;",
        )?;
    }
    if !columns.iter().any(|c| c == "incident_task_id") {
        tx.execute_batch(
            "ALTER TABLE automation_run ADD COLUMN incident_task_id BIGINT REFERENCES task(id) \
                 ON DELETE SET NULL ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED;",
        )?;
    }
    Ok(())
}

/// v139: `automation_trigger.task_data` and `task_files`, what a trigger hands on beside its title and
/// notes, and `automation_run.start_trigger`, `start_title`, `start_notes` and `start_data`, what the
/// trigger that started a run handed it. All NULL on every row already there: no trigger handed on
/// data or a file, and no run kept what it was handed. Added only where they are not there yet, v68's
/// guard and for v53's reason.
fn add_what_a_trigger_hands_on(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    for (table, columns) in [
        ("automation_trigger", &["task_data", "task_files"][..]),
        ("automation_run", &["start_trigger", "start_title", "start_notes", "start_data"][..]),
    ] {
        let there = column_names(tx, table)?;
        for column in columns {
            if !there.iter().any(|c| c == column) {
                tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} TEXT;"))?;
            }
        }
    }
    Ok(())
}

/// v141: `automation_trigger.task_kind` admits `asked`, a trigger handing on what its own script writes
/// beside its say that a run is to start.
///
/// **The `CHECK` is widened by v69's procedure, copied rather than called** — the reasons
/// [`admit_rejected_task_status`] gives at length — so the column keeps its place, and no row is
/// written. A declaration already wide is left as it is.
fn admit_what_the_asking_script_writes(ctx: &Ctx<'_>) -> Result<()> {
    /// The closed set as every store from v115 on declares it — frozen text, like every step's.
    const NARROW: &str = "CHECK(task_kind IN ('', 'fixed', 'file', 'script'))";
    /// The same set with the kind this step admits.
    const WIDE: &str = "CHECK(task_kind IN ('', 'fixed', 'file', 'script', 'asked'))";

    let declared: String = ctx.tx.query_row(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'automation_trigger'",
        [],
        |r| r.get(0),
    )?;
    if declared.contains(WIDE) {
        return Ok(());
    }
    if !declared.contains(NARROW) {
        return Err(super::StoreEngineError::UnrecognisedDdl { table: "automation_trigger", expected: NARROW });
    }
    let widened = declared.replace(NARROW, WIDE);

    let before = column_names(ctx.tx, "automation_trigger")?;
    ctx.tx.execute_batch("PRAGMA writable_schema = ON;")?;
    let wrote = ctx.tx.execute(
        "UPDATE sqlite_master SET sql = ?1 WHERE type = 'table' AND name = 'automation_trigger'",
        [&widened],
    );
    // `RESET` both shuts the door and drops the connection's parsed schema, so the very next
    // statement sees the widened `CHECK` instead of the one this connection read at open.
    ctx.tx.execute_batch("PRAGMA writable_schema = RESET;")?;
    wrote?;
    if column_names(ctx.tx, "automation_trigger")? != before {
        return Err(super::StoreEngineError::UnrecognisedDdl { table: "automation_trigger", expected: NARROW });
    }
    Ok(())
}

/// v142: `automation_trigger.task_key`, the key a trigger written with what it hands on hands on, and
/// `automation_run.start_key`, the key a trigger started a run with (`AMB-D-1137`). Both NULL on every
/// row already there: no trigger handed on a key, and no run kept one. Added only where they are not
/// there yet, v68's guard and for v53's reason.
fn add_the_key_a_trigger_hands_on(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    for (table, column) in [("automation_trigger", "task_key"), ("automation_run", "start_key")] {
        if !column_names(tx, table)?.iter().any(|c| c == column) {
            tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} TEXT;"))?;
        }
    }
    Ok(())
}

/// v143: `automation_trigger.task_priority`, the priority of the task a trigger files, and
/// `automation_trigger_value`, its classification (`AMB-D-1136`).
///
/// **No row is written.** The column is NULL on every trigger already there, and no trigger is given a
/// value. Added only where it is not there yet, v68's guard and for v53's reason.
fn let_a_trigger_classify_its_task(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_trigger")?.iter().any(|c| c == "task_priority") {
        tx.execute_batch(
            "ALTER TABLE automation_trigger ADD COLUMN task_priority TEXT \
             CHECK(task_priority IN ('high', 'medium', 'low'));",
        )?;
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS automation_trigger_value (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    trigger_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_trigger(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    dimension_id BIGINT NOT NULL DEFAULT 0 REFERENCES dimension(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    value_id BIGINT NOT NULL DEFAULT 0 REFERENCES dimension_value(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    UNIQUE (trigger_id, dimension_id)
);",
    )?;
    Ok(())
}

/// v144: `run_limit`, the most runs of an automation that go at once across its roles (`AMB-D-1145`), on
/// the draft (`automation`), on each saved version (`automation_version`) and on each launch
/// (`automation_launch`). NULL on every row already there: no limit, so as many runs go at once as the
/// roles' headcounts come to, as before. Added only where they are not there yet, v68's guard and for
/// v53's reason.
fn add_the_run_limit(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    for table in ["automation", "automation_version", "automation_launch"] {
        if !column_names(tx, table)?.iter().any(|c| c == "run_limit") {
            tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN run_limit BIGINT;"))?;
        }
    }
    Ok(())
}

/// v145: `automation_trigger.refused_at` and `refused_why`, when a trigger last could not start a run
/// and why (`AMB-D-1136`). Both NULL on every row already there.
///
/// **Appended only where missing**, v68's guard and for v53's reason. Both are nullable with no default
/// but NULL, so `ALTER TABLE` adds them as they stand; the `CHECK` is the one every timestamp column
/// carries, frozen here as text.
fn let_a_trigger_keep_why_it_could_not_start(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let there = column_names(tx, "automation_trigger")?;
    if !there.iter().any(|c| c == "refused_at") {
        tx.execute_batch(
            "ALTER TABLE automation_trigger ADD COLUMN refused_at TEXT CHECK(refused_at GLOB \
             '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z');",
        )?;
    }
    if !there.iter().any(|c| c == "refused_why") {
        tx.execute_batch("ALTER TABLE automation_trigger ADD COLUMN refused_why TEXT;")?;
    }
    Ok(())
}

/// v146: `automation_trigger.waiting_since`, since when a trigger has been held back by the most runs of
/// its automation that go at once alone (`AMB-D-1145`). NULL on every row already there.
///
/// **Appended only where missing**, v68's guard and for v53's reason. Nullable with no default but NULL,
/// so `ALTER TABLE` adds it as it stands; the `CHECK` is the one every timestamp column carries, frozen
/// here as text.
fn let_a_trigger_keep_since_when_it_waits(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_trigger")?.iter().any(|c| c == "waiting_since") {
        tx.execute_batch(
            "ALTER TABLE automation_trigger ADD COLUMN waiting_since TEXT CHECK(waiting_since GLOB \
             '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z');",
        )?;
    }
    Ok(())
}

/// v151: `viewer_send.keys_kept` and `reread_waits` — how many keys the deleting of the server's leftover
/// run rows has read past that stay there, and whether the `reread` that ends it was held back for not
/// fitting what was left of the day. NULL on the row already there, which reads as "none counted" and
/// "not held back".
///
/// **A deleting not finished yet is sent back to the beginning** (`strays_read_to` to NULL), so what it
/// counts covers the whole server: nothing was counted on the pages it had already read.
///
/// **Appended only where missing**, v68's guard and for v53's reason. Nullable with no default but NULL,
/// so `ALTER TABLE` adds each as it stands.
fn let_the_carrier_count_what_the_reread_would_cost(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let there = column_names(tx, "viewer_send")?;
    for (name, decl) in [("keys_kept", "BIGINT"), ("reread_waits", "BIGINT CHECK(reread_waits IN (0, 1))")] {
        if !there.iter().any(|c| c == name) {
            tx.execute_batch(&format!("ALTER TABLE viewer_send ADD COLUMN {name} {decl};"))?;
        }
    }
    tx.execute_batch(
        "UPDATE viewer_send SET strays_read_to = NULL WHERE strays = 1 AND strays_gone_at IS NULL;",
    )?;
    Ok(())
}

/// v153: what `viewer_send` knows of the server's leftover automation rows goes back to "not read yet",
/// "not deleted yet", "none counted" and "not held back", so the next turn reads the server again.
///
/// **What was read before counted only `automation_run*` keys.** `automation_launch*` joined the rows the
/// Viewer is not sent afterwards, and a server read once — whether it held run rows or not — is never
/// read again, so the launch rows an older build placed would stay there for good.
///
/// `spent`, `spent_on`, `placed`, `seq`, `version` and `build` are left as they are: what the day spent
/// and where the sending stands do not change. The table is this device's alone, so the change feed is
/// not written.
fn read_the_server_again_for_leftover_launches(ctx: &Ctx<'_>) -> Result<()> {
    ctx.tx.execute_batch(
        "UPDATE viewer_send SET strays = NULL, strays_read_to = NULL, strays_gone_at = NULL, \
         keys_kept = NULL, reread_waits = NULL;",
    )?;
    Ok(())
}

/// v149: `viewer_send.strays`, `strays_read_to` and `strays_gone_at` — whether the server holds run rows
/// an older build placed, how far reading it for them got, and when the last of them was deleted. NULL on
/// the row already there, which reads as "not read yet" and "not deleted yet".
///
/// **Appended only where missing**, v68's guard and for v53's reason. Nullable with no default but NULL,
/// so `ALTER TABLE` adds each as it stands.
fn let_the_carrier_keep_the_servers_leftover_runs(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let there = column_names(tx, "viewer_send")?;
    for (name, decl) in [
        ("strays", "BIGINT CHECK(strays IN (0, 1))"),
        ("strays_read_to", "TEXT"),
        ("strays_gone_at", "TEXT"),
    ] {
        if !there.iter().any(|c| c == name) {
            tx.execute_batch(&format!("ALTER TABLE viewer_send ADD COLUMN {name} {decl};"))?;
        }
    }
    Ok(())
}

/// v150: `feed_reader`, the change feed's registered readers, and the Viewer's carrier as the first of
/// them — `viewer_send.cursor` moves to its line and leaves `viewer_send`.
///
/// **Created where missing**, since genesis already makes the table from today's registry before this
/// chain runs. **Moved only where the column is there**, v68's guard and for v53's reason: a store that
/// had no `viewer_send` before genesis made one has nothing to move, and its carrier has read nothing.
///
/// The line reads as "reading" where the carrier would be read for on its next turn: a server is set up
/// (`worker_url` and `auth_token` both written), the switch is not off (an absent switch is on), and the
/// carrier has read something out (a cursor and a version both at zero is a carrier that has not). Any
/// other carrier is one nothing waits for, and its next turn writes its line again.
///
/// `cursor` is a plain column, named by no foreign key or index, so it is dropped as it is.
fn register_the_viewer_as_a_feed_reader(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS feed_reader (\
             name TEXT PRIMARY KEY NOT NULL, \
             cursor BIGINT NOT NULL, \
             reading INTEGER CHECK(reading IN (0, 1)) NOT NULL\
         );",
    )?;
    if !column_names(tx, "viewer_send")?.iter().any(|c| c == "cursor") {
        return Ok(());
    }
    tx.execute_batch(
        "INSERT OR IGNORE INTO feed_reader (name, cursor, reading) \
         SELECT 'viewer', cursor, \
                CASE WHEN (cursor <> 0 OR version <> 0) \
                      AND COALESCE((SELECT sending FROM viewer_switch WHERE id = 1), 1) = 1 \
                      AND EXISTS (SELECT 1 FROM secret WHERE area = 'viewer' AND project_id IS NULL \
                                    AND owner_id IS NULL AND field_key = 'worker_url' AND trim(value) <> '') \
                      AND EXISTS (SELECT 1 FROM secret WHERE area = 'viewer' AND project_id IS NULL \
                                    AND owner_id IS NULL AND field_key = 'auth_token' AND trim(value) <> '') \
                     THEN 1 ELSE 0 END \
           FROM viewer_send WHERE id = 1;
         ALTER TABLE viewer_send DROP COLUMN cursor;",
    )?;
    Ok(())
}

/// v147: **every built-in that splits by an axis is brought to the axis's values as they stand**
/// (`AMB-D-972`, `AMB-D-973`). The ways out stopped following the axis while the built-in was gone, and
/// came back without being brought up to date, so a store whose axis moved in between kept ways out its
/// values no longer name and lacked ones they do — a task carrying a value added then left by
/// [`V147_UNSORTED`]. An action placed on an archived automation cannot be deleted and written again,
/// so the chain is what puts it right.
///
/// What following the axis wrote then is written here, in the same order, on each split's action and on
/// the step inside it alike:
///
/// - a way out its axis's values no longer name goes — the error way out [`V147_ERROR_EXIT`] stays —
///   with every line hanging on it, inside the action and on the automations: an edge that leaves by
///   it or returns to it, a wire that carries what it hands on, and what it declares it hands on;
/// - a value with no way out is given one at the bottom, on the step and on the action, and the line
///   inside the action that returns it from the step to the action. **No line is drawn on an
///   automation** (`AMB-D-1140`);
/// - the ways out are put in the axis's order after the error way out, only where they stand in
///   another.
///
/// The ways out are the axis's values in its order, closed ones too, a name once, none for a value
/// named [`V147_UNSORTED`] or [`V147_ERROR_EXIT`], and [`V147_UNSORTED`] last. **A value renamed is
/// not followed as a rename**: which name it had before is kept nowhere, so its old way out goes and a
/// new one is written.
///
/// **An action left with no axis is skipped**, since running it already leaves by the error way out,
/// and so is one holding no step, which following the axis refused. Placements, the action's saved
/// versions and runs' copies are not touched, and no task is.
fn bring_the_splits_to_their_axes(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let mut splits: Vec<(i64, i64, i64)> = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT id, entry_step_id, builtin_dimension_id FROM automation_action \
             WHERE builtin = ?1 AND builtin_dimension_id IS NOT NULL AND entry_step_id IS NOT NULL ORDER BY id",
        )?;
        let rows = stmt.query_map([V147_SPLIT_BY_DIM], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        for row in rows {
            splits.push(row?);
        }
    }
    if splits.is_empty() {
        return Ok(());
    }
    let now = crate::time::Timestamp::now().to_rfc3339_z();
    // One owner's ways out in display order, as `(id, name)`.
    let exits_of = |kind: &str, owner: i64| -> Result<Vec<(i64, String)>> {
        let mut stmt = tx.prepare(
            "SELECT id, name FROM automation_exit WHERE owner_kind = ?1 AND owner_id = ?2 ORDER BY order_key, id",
        )?;
        let rows = stmt.query_map(rusqlite::params![kind, owner], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    };
    let named = |kind: &str, owner: i64, name: &str| -> Result<Option<i64>> {
        Ok(tx
            .query_row(
                "SELECT id FROM automation_exit WHERE owner_kind = ?1 AND owner_id = ?2 AND name = ?3 \
                 ORDER BY id LIMIT 1",
                rusqlite::params![kind, owner, name],
                |r| r.get(0),
            )
            .optional()?)
    };
    // The key after the last way out of one owner, leaving one out where it is the one being moved.
    let bottom = |kind: &str, owner: i64, moving: Option<i64>| -> Result<String> {
        let last: Option<String> = tx
            .query_row(
                "SELECT order_key FROM automation_exit WHERE owner_kind = ?1 AND owner_id = ?2 AND id IS NOT ?3 \
                 ORDER BY order_key DESC LIMIT 1",
                rusqlite::params![kind, owner, moving],
                |r| r.get(0),
            )
            .optional()?;
        Ok(crate::order::legacy::key_between(last.as_deref(), None))
    };
    let written = |kind: &str, owner: i64, name: &str| -> Result<i64> {
        if let Some(id) = named(kind, owner, name)? {
            return Ok(id);
        }
        tx.execute(
            "INSERT INTO automation_exit (owner_kind, owner_id, name, order_key, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            rusqlite::params![kind, owner, name, bottom(kind, owner, None)?, now],
        )?;
        Ok(tx.last_insert_rowid())
    };

    for (action_id, step_id, axis) in splits {
        let mut wanted: Vec<String> = Vec::new();
        {
            let mut stmt =
                tx.prepare("SELECT name FROM dimension_value WHERE dimension_id = ?1 ORDER BY order_key, id")?;
            let rows = stmt.query_map([axis], |r| r.get::<_, String>(0))?;
            for name in rows {
                let name = name?;
                if name != V147_UNSORTED && name != V147_ERROR_EXIT && !wanted.contains(&name) {
                    wanted.push(name);
                }
            }
        }
        wanted.push(V147_UNSORTED.to_string());
        let owners = [("step", step_id), ("action", action_id)];

        let mut gone: Vec<i64> = Vec::new();
        for (kind, owner) in owners {
            for (id, name) in exits_of(kind, owner)? {
                if name != V147_ERROR_EXIT && !wanted.contains(&name) {
                    gone.push(id);
                }
            }
        }
        if !gone.is_empty() {
            let exits = gone.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
            let ports = format!("SELECT id FROM automation_port WHERE owner_kind = 'exit' AND owner_id IN ({exits})");
            tx.execute_batch(&format!(
                "DELETE FROM automation_wire WHERE from_exit_id IN ({exits}) \
                     OR from_port_id IN ({ports}) OR to_port_id IN ({ports});
                 DELETE FROM automation_edge WHERE exit_id IN ({exits}) OR exit_to_id IN ({exits});
                 DELETE FROM automation_port WHERE owner_kind = 'exit' AND owner_id IN ({exits});
                 DELETE FROM automation_exit WHERE id IN ({exits});"
            ))?;
        }

        for name in &wanted {
            let from = written("step", step_id, name)?;
            let to = written("action", action_id, name)?;
            let drawn: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM automation_edge WHERE owner_kind = 'action' AND from_id = ?1 AND exit_id = ?2)",
                rusqlite::params![step_id, from],
                |r| r.get(0),
            )?;
            if drawn {
                continue;
            }
            let last: Option<String> = tx
                .query_row(
                    "SELECT order_key FROM automation_edge WHERE owner_kind = 'action' AND owner_id = ?1 \
                     ORDER BY order_key DESC LIMIT 1",
                    [action_id],
                    |r| r.get(0),
                )
                .optional()?;
            tx.execute(
                "INSERT INTO automation_edge (owner_kind, owner_id, from_id, exit_id, to_id, ends, exit_to_id, \
                     max_times, order_key, created_at, updated_at) \
                 VALUES ('action', ?1, ?2, ?3, NULL, 'exit', ?4, NULL, ?5, ?6, ?6)",
                rusqlite::params![
                    action_id,
                    step_id,
                    from,
                    to,
                    crate::order::legacy::key_between(last.as_deref(), None),
                    now
                ],
            )?;
        }

        for (kind, owner) in owners {
            let standing: Vec<String> =
                exits_of(kind, owner)?.into_iter().map(|(_, name)| name).filter(|n| n != V147_ERROR_EXIT).collect();
            if standing == wanted {
                continue;
            }
            for name in &wanted {
                let Some(id) = named(kind, owner, name)? else { continue };
                tx.execute(
                    "UPDATE automation_exit SET order_key = ?1, updated_at = ?2 WHERE id = ?3",
                    rusqlite::params![bottom(kind, owner, Some(id))?, now, id],
                )?;
            }
        }
    }
    Ok(())
}

/// The key of the built-in that splits by an axis, as it stood at v147.
const V147_SPLIT_BY_DIM: &str = "split_by_dim";

/// The way out of the built-in that splits by an axis which a task carrying no value leaves by, as it
/// stood at v147.
const V147_UNSORTED: &str = "分類なし";

/// The name of the error way out every step and action holds, as it stood at v147.
const V147_ERROR_EXIT: &str = "*";

/// The key of the built-in that takes a task, as it stood at v138.
const V138_TAKE_TASK: &str = "take_task";

/// The way out of the built-in that takes a task which it left by when none could be taken, as it stood
/// before v138.
const V138_NONE_TO_TAKE: &str = "着手できるタスクが無い";

/// The setting of the built-in that takes a task which chose whether it waited for one, as it stood
/// before v138.
const V138_WHEN_NONE: &str = "着手できるタスクが無いとき";

/// v130: `automation_launch_role`, **how many are in each role for one launch** — copied from the
/// definition when the launch opens, and changed on the launch alone from then on.
///
/// **The table is `CREATE TABLE IF NOT EXISTS` over frozen text**, for v50's reason.
///
/// Each launch `running` or `paused` is given one row per role of its automation's newest saved version
/// (its `roles` JSON), at the headcount written there; where the automation has no saved version, the
/// roles of its draft. That is the headcount the launch's seats were read from until now, so nothing
/// under way changes. An ended launch is given none: nothing reads it again.
///
/// **Only the automation tables are read and written.** A store with no automation creates an empty
/// table and writes nothing.
fn give_each_launch_its_headcount(ctx: &Ctx<'_>) -> Result<()> {
    const TS: &str = "'[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'";
    let tx = ctx.tx;
    tx.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS automation_launch_role (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    launch_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_launch(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    role_id BIGINT NOT NULL DEFAULT 0,
    headcount BIGINT NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB {TS}),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB {TS}),
    UNIQUE (launch_id, role_id)
);"
    ))?;
    let mut standing: Vec<(i64, i64)> = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT id, automation_id FROM automation_launch WHERE status IN ('running', 'paused') ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        for row in rows {
            standing.push(row?);
        }
    }
    let now = crate::time::Timestamp::now().to_rfc3339_z();
    for (launch_id, automation_id) in standing {
        let saved: Option<String> = tx
            .query_row(
                "SELECT roles FROM automation_version WHERE automation_id = ?1 ORDER BY version DESC LIMIT 1",
                [automation_id],
                |r| r.get(0),
            )
            .optional()?;
        let mut roles: Vec<(i64, i64)> = Vec::new();
        match saved {
            Some(json) => {
                let parsed: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap_or_default();
                for role in parsed {
                    let Some(id) = role.get("id").and_then(serde_json::Value::as_i64) else { continue };
                    let headcount = role.get("headcount").and_then(serde_json::Value::as_i64).unwrap_or(1);
                    roles.push((id, headcount));
                }
            }
            None => {
                let mut stmt =
                    tx.prepare("SELECT id, headcount FROM automation_role WHERE automation_id = ?1 ORDER BY id")?;
                let rows = stmt.query_map([automation_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
                for row in rows {
                    roles.push(row?);
                }
            }
        }
        for (role_id, headcount) in roles {
            tx.execute(
                "INSERT OR IGNORE INTO automation_launch_role (launch_id, role_id, headcount, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?4)",
                rusqlite::params![launch_id, role_id, headcount, now],
            )?;
        }
    }
    Ok(())
}

/// v127: **every automation has at least one role** from here on, so one that has none is given one —
/// named after it as `ops::automation::born_role` names one, one in it, with no icon, agent or model.
/// The draft gets the row, and the newest saved version, where it holds no role, gets the same role in
/// its JSON: a draft that read as its newest version before this still does
/// (`ops::automation::unsaved`).
///
/// **Where its round starts** is the placement the line out of the entry's [`V127_TAKEN`] goes to — the
/// way out of the built-in that takes a task, once it has taken one — read off the draft for the row
/// and off the version's own entry and lines for its copy. An entry with no such line (one that files a
/// task, or no entry at all) leaves the role starting nowhere.
///
/// Where the draft already has a role and only the version holds none, the version's role is given an id
/// no row has had, and the id is taken off the table's sequence, so no role written later is given it.
///
/// **Only the automation tables are read and written.** A store with no automation reads one empty table
/// and writes nothing.
fn give_every_automation_a_role(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let now = crate::time::Timestamp::now().to_rfc3339_z();
    let mut automations: Vec<(i64, String, Option<i64>)> = Vec::new();
    {
        let mut stmt = tx.prepare("SELECT id, name, entry_placement_id FROM automation ORDER BY id")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        for row in rows {
            automations.push(row?);
        }
    }
    for (automation_id, name, entry) in automations {
        let name = format!("{name}の係");
        let has_role: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM automation_role WHERE automation_id = ?1)",
            [automation_id],
            |r| r.get(0),
        )?;
        let mut drafted = None;
        if !has_role {
            let starts = match entry {
                Some(entry) => taken_goes_to_in_draft(tx, automation_id, entry)?,
                None => None,
            };
            tx.execute(
                "INSERT INTO automation_role (automation_id, name, icon, entry_placement_id, agent, model, \
                     order_key, headcount, created_at, updated_at) \
                 VALUES (?1, ?2, NULL, ?3, NULL, NULL, 'm', 1, ?4, ?4)",
                rusqlite::params![automation_id, name, starts, now],
            )?;
            drafted = Some(tx.last_insert_rowid());
        }

        let latest: Option<(i64, Option<i64>, String, String)> = tx
            .query_row(
                "SELECT id, entry_placement_id, edges, roles FROM automation_version WHERE automation_id = ?1 \
                 ORDER BY version DESC LIMIT 1",
                [automation_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((version_id, version_entry, edges, roles)) = latest else { continue };
        let holds_none = roles.is_empty()
            || serde_json::from_str::<Vec<serde_json::Value>>(&roles).is_ok_and(|roles| roles.is_empty());
        if !holds_none {
            continue;
        }
        let role_id = match drafted {
            Some(id) => id,
            None => an_unused_role_id(tx)?,
        };
        let starts = match version_entry {
            Some(entry) => taken_goes_to_in_version(tx, &edges, entry)?,
            None => None,
        };
        let role = serde_json::json!([{
            "id": role_id,
            "automation_id": automation_id,
            "name": name,
            "headcount": 1,
            "icon": null,
            "entry_placement_id": starts,
            "agent": null,
            "model": null,
            "order_key": "m",
            "created_at": now,
            "updated_at": now,
        }]);
        tx.execute(
            "UPDATE automation_version SET roles = ?1 WHERE id = ?2",
            rusqlite::params![role.to_string(), version_id],
        )?;
    }
    Ok(())
}

/// The name of the way out of the built-in that takes a task which it leaves by once it has taken one,
/// as it stood at v127.
const V127_TAKEN: &str = "着手した";

/// Where the line out of the draft's entry by [`V127_TAKEN`] goes, on the automation's own picture — a
/// placement of the same automation, or `None` where no such line goes on to one.
fn taken_goes_to_in_draft(tx: &Transaction<'_>, automation_id: i64, entry: i64) -> Result<Option<i64>> {
    Ok(tx
        .query_row(
            "SELECT e.to_id FROM automation_edge e JOIN automation_exit x ON x.id = e.exit_id \
             WHERE e.owner_kind = 'automation' AND e.owner_id = ?1 AND e.from_id = ?2 AND e.ends = 'go' \
               AND x.name = ?3 \
               AND EXISTS (SELECT 1 FROM automation_placement p WHERE p.id = e.to_id AND p.automation_id = ?1) \
             ORDER BY e.order_key, e.id LIMIT 1",
            rusqlite::params![automation_id, entry, V127_TAKEN],
            |r| r.get(0),
        )
        .optional()?)
}

/// [`taken_goes_to_in_draft`], off the lines a saved version holds. A way out is named by its row, so
/// its name is read from there; a line whose way out is gone since leads nowhere.
fn taken_goes_to_in_version(tx: &Transaction<'_>, edges: &str, entry: i64) -> Result<Option<i64>> {
    let Ok(edges) = serde_json::from_str::<Vec<serde_json::Value>>(edges) else { return Ok(None) };
    for edge in edges {
        let field = |key: &str| edge.get(key).and_then(serde_json::Value::as_i64);
        if field("from_id") != Some(entry) || edge.get("ends").and_then(serde_json::Value::as_str) != Some("go") {
            continue;
        }
        let (Some(exit_id), Some(to_id)) = (field("exit_id"), field("to_id")) else { continue };
        let exit: Option<String> = tx
            .query_row("SELECT name FROM automation_exit WHERE id = ?1", [exit_id], |r| r.get(0))
            .optional()?;
        if exit.as_deref() == Some(V127_TAKEN) {
            return Ok(Some(to_id));
        }
    }
    Ok(None)
}

/// **An id for a role no row has had**, taken off `automation_role`'s sequence so no role written later
/// is given it — the way a row inserted and deleted would leave the sequence.
fn an_unused_role_id(tx: &Transaction<'_>) -> Result<i64> {
    let id: i64 = tx.query_row(
        "SELECT MAX(COALESCE((SELECT MAX(id) FROM automation_role), 0), \
                    COALESCE((SELECT seq FROM sqlite_sequence WHERE name = 'automation_role'), 0)) + 1",
        [],
        |r| r.get(0),
    )?;
    let moved = tx.execute("UPDATE sqlite_sequence SET seq = ?1 WHERE name = 'automation_role'", [id])?;
    if moved == 0 {
        tx.execute("INSERT INTO sqlite_sequence (name, seq) VALUES ('automation_role', ?1)", [id])?;
    }
    Ok(id)
}

/// v123: `automation_role.headcount`, how many are in a role, `1` on every row already there — and
/// `automation.max_concurrent_runs` gone, since how many tasks go at once is the roles' headcount now.
///
/// **The roles a saved version holds are given the same `1`.** A draft is told apart from its newest
/// version by comparing the two as JSON (`ops::automation::unsaved`), and a role read back with a
/// headcount next to one saved without would make every automation look changed. A version that holds
/// no role (`[]`) is not touched, so a store with no automation in it only has its empty tables' columns
/// added and dropped.
///
/// **Added and dropped only where needed**, v68's guard and for v53's reason.
fn give_each_role_a_headcount(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_role")?.iter().any(|c| c == "headcount") {
        tx.execute_batch("ALTER TABLE automation_role ADD COLUMN headcount BIGINT NOT NULL DEFAULT 1;")?;
    }
    if column_names(tx, "automation")?.iter().any(|c| c == "max_concurrent_runs") {
        tx.execute_batch("ALTER TABLE automation DROP COLUMN max_concurrent_runs;")?;
    }

    let mut versions: Vec<(i64, String)> = Vec::new();
    {
        let mut stmt = tx.prepare("SELECT id, roles FROM automation_version WHERE roles NOT IN ('', '[]')")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        for row in rows {
            versions.push(row?);
        }
    }
    for (version_id, roles) in versions {
        let Ok(mut roles) = serde_json::from_str::<Vec<serde_json::Value>>(&roles) else { continue };
        let mut changed = false;
        for role in roles.iter_mut() {
            let Some(map) = role.as_object_mut() else { continue };
            if !map.contains_key("headcount") {
                map.insert("headcount".to_string(), serde_json::Value::from(1));
                changed = true;
            }
        }
        if changed {
            tx.execute(
                "UPDATE automation_version SET roles = ?1 WHERE id = ?2",
                rusqlite::params![serde_json::Value::Array(roles).to_string(), version_id],
            )?;
        }
    }
    Ok(())
}

/// v124: `task.made_in_run_step_id`, the step execution a task was filed in. NULL on every row already
/// there: no task said which step filed it until now, and nothing kept elsewhere can be matched back.
///
/// **Appended only where missing**, v68's guard and for v53's reason. Nullable with no default, which
/// is what lets a column carrying a key be added in place — so a store that never ran an automation
/// is moved by adding an empty column and nothing else.
fn let_a_task_say_which_step_filed_it(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "task")?.iter().any(|c| c == "made_in_run_step_id") {
        tx.execute_batch(
            "ALTER TABLE task ADD COLUMN made_in_run_step_id BIGINT REFERENCES automation_run_step(id) \
                 ON DELETE SET NULL ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED;",
        )?;
    }
    Ok(())
}

/// v122: `automation_trigger.condition_role_id`, the role the tasks a trigger's condition counts are
/// worked under. NULL on every row already there: a condition counted every role's tasks until now.
///
/// **Appended only where missing**, v68's guard and for v53's reason. Nullable with no default, which
/// is what lets a column carrying a key be added in place.
fn let_a_condition_count_one_role(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_trigger")?.iter().any(|c| c == "condition_role_id") {
        tx.execute_batch(
            "ALTER TABLE automation_trigger ADD COLUMN condition_role_id BIGINT REFERENCES automation_role(id) \
                 ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED;",
        )?;
    }
    Ok(())
}

/// v119: `automation_trigger`, an automation's triggers, one row each — and the `automation.trigger_*`
/// columns that held the one trigger an automation had, gone.
///
/// The trigger already written becomes its automation's first row, under the same answers, `enabled`
/// and with no `last_filed_at`: no time it filed a task was kept. Its `order_key` is `m`, the key
/// `crate::order::legacy::key_between` gives the first of an empty set. It is dated from when its
/// automation was last written, the latest the trigger can have been (from its `next_at` on a row never
/// dated).
///
/// **Each part only where it is still to do.** The table is laid down only where it is missing, and the
/// columns are moved and dropped only where they are still there: a store whose automation table was
/// created in the live shape has none of them. A column is dropped in place, not by rebuilding the table,
/// for v106's reason.
fn give_the_triggers_a_table_of_their_own(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    tx.execute_batch(AUTOMATION_TRIGGER_TABLE)?;
    let cols = column_names(tx, "automation")?;
    if !cols.iter().any(|c| c == "trigger_when_kind") {
        return Ok(());
    }
    tx.execute_batch(
        "INSERT INTO automation_trigger (automation_id, enabled, name, role_id, when_kind, every_minutes, \
             condition_filter, condition_below, script_program, script_args, script_timeout_minutes, \
             task_kind, task_title, task_notes, task_path, task_script_program, task_script_args, \
             task_script_timeout_minutes, next_at, last_filed_at, order_key, created_at, updated_at) \
         SELECT id, 1, COALESCE(trigger_name, ''), trigger_role_id, trigger_when_kind, trigger_every_minutes, \
             trigger_condition_filter, trigger_condition_below, trigger_script_program, trigger_script_args, \
             trigger_script_timeout_minutes, trigger_task_kind, trigger_task_title, trigger_task_notes, \
             trigger_task_path, trigger_task_script_program, trigger_task_script_args, \
             trigger_task_script_timeout_minutes, trigger_next_at, NULL, 'm', \
             COALESCE(NULLIF(updated_at, ''), trigger_next_at), COALESCE(NULLIF(updated_at, ''), trigger_next_at) \
         FROM automation WHERE trigger_when_kind IS NOT NULL ORDER BY id;",
    )?;
    for column in [
        "trigger_when_kind",
        "trigger_every_minutes",
        "trigger_condition_filter",
        "trigger_condition_below",
        "trigger_script_program",
        "trigger_script_args",
        "trigger_script_timeout_minutes",
        "trigger_task_kind",
        "trigger_task_title",
        "trigger_task_notes",
        "trigger_task_path",
        "trigger_task_script_program",
        "trigger_task_script_args",
        "trigger_task_script_timeout_minutes",
        "trigger_name",
        "trigger_role_id",
        "trigger_next_at",
    ] {
        if cols.iter().any(|c| c == column) {
            tx.execute_batch(&format!("ALTER TABLE automation DROP COLUMN {column};"))?;
        }
    }
    Ok(())
}

/// v120: the `automation_launch` table, and `automation_run.launch_id`, the launch a run was started in.
///
/// **The table is `CREATE TABLE IF NOT EXISTS` over frozen text**, for v50's reason. **The column is
/// appended only where missing**, v68's guard and for v53's reason; it may be added by `ALTER TABLE`
/// because it has no default but NULL.
///
/// Each run `running` or `paused` is given a launch of its own, with its status, its project and who
/// started it, and its time as the launch's. A run that is over is left in none: nothing pauses or
/// stops it again, and nothing joins it.
fn let_a_launch_hold_its_runs(ctx: &Ctx<'_>) -> Result<()> {
    const TS: &str = "'[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'";
    let tx = ctx.tx;
    tx.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS automation_launch (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    automation_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    project_id BIGINT NOT NULL DEFAULT 0 REFERENCES project(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    status TEXT NOT NULL DEFAULT '' CHECK(status IN ('', 'running', 'paused', 'ended')),
    started_by_kind TEXT CHECK(started_by_kind IN ('human', 'ai')),
    ended_at TEXT CHECK(ended_at GLOB {TS}),
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB {TS}),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB {TS})
);"
    ))?;
    if !column_names(tx, "automation_run")?.iter().any(|c| c == "launch_id") {
        tx.execute_batch(
            "ALTER TABLE automation_run ADD COLUMN launch_id BIGINT REFERENCES automation_launch(id) \
                 ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED;",
        )?;
    }
    let mut stmt = tx.prepare(
        "SELECT id, automation_id, project_id, status, started_by_kind, created_at, updated_at \
         FROM automation_run WHERE status IN ('running', 'paused') AND launch_id IS NULL ORDER BY id",
    )?;
    struct UnderWay {
        run: i64,
        automation: i64,
        project: i64,
        status: String,
        by: Option<String>,
        created: String,
        updated: String,
    }
    let under_way: Vec<UnderWay> = stmt
        .query_map([], |r| {
            Ok(UnderWay {
                run: r.get(0)?,
                automation: r.get(1)?,
                project: r.get(2)?,
                status: r.get(3)?,
                by: r.get(4)?,
                created: r.get(5)?,
                updated: r.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    for u in under_way {
        tx.execute(
            "INSERT INTO automation_launch (automation_id, project_id, status, started_by_kind, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![u.automation, u.project, u.status, u.by, u.created, u.updated],
        )?;
        let launch = tx.last_insert_rowid();
        tx.execute("UPDATE automation_run SET launch_id = ?1 WHERE id = ?2", rusqlite::params![launch, u.run])?;
    }
    Ok(())
}

/// v128: `automation_run.role_id`, **the role a run is a seat of** — set at launch and kept until the
/// run ends, the run taking only tasks worked under it.
///
/// **A run under way** (`running` or `paused`) is given the role of the last of its rounds worked under
/// one (`automation_run_task.role_id`, the highest `seq` that has one). A run that has not taken a task
/// under any role yet is given the first role of its automation, in the order they are defined in, that
/// names where its round starts — the role a launch gives a run that finds no task. Where there is none,
/// it is left NULL and takes what its copies start, as before. **A run that has ended is left NULL.**
///
/// **Only the automation tables are read and written.** A store with no automation adds the column to an
/// empty table and writes nothing.
fn seat_every_run_under_way(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_run")?.iter().any(|c| c == "role_id") {
        tx.execute_batch(
            "ALTER TABLE automation_run ADD COLUMN role_id BIGINT REFERENCES automation_role(id) \
             ON DELETE SET NULL ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED;",
        )?;
    }
    tx.execute_batch(
        "UPDATE automation_run SET role_id = COALESCE(
             (SELECT t.role_id FROM automation_run_task t
              WHERE t.run_id = automation_run.id AND t.role_id IS NOT NULL
              ORDER BY t.seq DESC LIMIT 1),
             (SELECT r.id FROM automation_role r
              WHERE r.automation_id = automation_run.automation_id AND r.entry_placement_id IS NOT NULL
              ORDER BY r.order_key, r.id LIMIT 1))
         WHERE status IN ('running', 'paused') AND role_id IS NULL;",
    )?;
    Ok(())
}

/// v126: `automation_run_step.exit_code`, what the program of an agent's step that failed its run
/// exited with.
///
/// **Only where it is not there yet.** A store whose table was created in the live shape already has it.
fn let_a_step_keep_its_exit_code(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_run_step")?.iter().any(|c| c == "exit_code") {
        tx.execute_batch("ALTER TABLE automation_run_step ADD COLUMN exit_code BIGINT;")?;
    }
    Ok(())
}

/// v121: `automation_run_pass.placement_id`, the spot of the picture whose step filed the task passed on.
///
/// **Only where it is not there yet.** A store whose table was created in the live shape already has it.
fn let_a_pass_say_which_spot_filed_it(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_run_pass")?.iter().any(|c| c == "placement_id") {
        tx.execute_batch("ALTER TABLE automation_run_pass ADD COLUMN placement_id BIGINT;")?;
    }
    Ok(())
}

/// v118: `automation_run_pass`, the tasks a round filed for another role to work.
///
/// **The table is laid down here in frozen text** as well as by genesis, for the reason v53's are.
fn let_a_round_pass_a_task_on(ctx: &Ctx<'_>) -> Result<()> {
    ctx.tx.execute_batch(AUTOMATION_RUN_PASS_TABLE)?;
    Ok(())
}

/// The table v118 lays down — frozen text, like every step's.
const AUTOMATION_RUN_PASS_TABLE: &str = r"
CREATE TABLE IF NOT EXISTS automation_run_pass (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    run_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_run(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    run_task_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_run_task(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    to_role_id BIGINT REFERENCES automation_role(id) ON DELETE SET NULL ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    task_id BIGINT REFERENCES task(id) ON DELETE SET NULL ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
";

/// The table v119 lays down — frozen text, like every step's.
const AUTOMATION_TRIGGER_TABLE: &str = r"
CREATE TABLE IF NOT EXISTS automation_trigger (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    automation_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    enabled BOOLEAN NOT NULL DEFAULT 0 CHECK(enabled IN (0, 1)),
    name TEXT NOT NULL DEFAULT '',
    role_id BIGINT REFERENCES automation_role(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    when_kind TEXT NOT NULL DEFAULT '' CHECK(when_kind IN ('', 'every', 'idle', 'tasks', 'script')),
    every_minutes BIGINT,
    condition_filter TEXT,
    condition_below BIGINT,
    script_program TEXT,
    script_args TEXT NOT NULL DEFAULT '',
    script_timeout_minutes BIGINT,
    task_kind TEXT NOT NULL DEFAULT '' CHECK(task_kind IN ('', 'fixed', 'file', 'script')),
    task_title TEXT,
    task_notes TEXT,
    task_path TEXT,
    task_script_program TEXT,
    task_script_args TEXT NOT NULL DEFAULT '',
    task_script_timeout_minutes BIGINT,
    next_at TEXT NOT NULL DEFAULT '' CHECK(next_at = '' OR next_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    last_filed_at TEXT CHECK(last_filed_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    order_key TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
";

/// v117: `automation_action_step.expected_minutes` and `automation_run_def.expected_minutes` — how long
/// a step is expected to take, and that as a run copied it at launch.
///
/// **Appended only where missing**, v68's guard and for v53's reason. Both are nullable with no
/// default: NULL is the default the model puts in.
fn let_a_step_say_how_long_it_takes(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    for table in ["automation_action_step", "automation_run_def"] {
        if !column_names(tx, table)?.iter().any(|c| c == "expected_minutes") {
            tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN expected_minutes BIGINT;"))?;
        }
    }
    Ok(())
}

/// v116: `automation.trigger_name` and `automation.trigger_role_id`, what a trigger is called and the
/// role the task it files is worked under. Every trigger already there is called '' and names no role.
///
/// **Each only where it is not there yet.** A store whose automation table was created in the live shape
/// already has them.
fn let_a_trigger_have_a_name_and_a_role(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let cols = column_names(tx, "automation")?;
    if !cols.iter().any(|c| c == "trigger_name") {
        tx.execute_batch(
            "ALTER TABLE automation ADD COLUMN trigger_name TEXT;
             UPDATE automation SET trigger_name = '' WHERE trigger_when_kind IS NOT NULL;",
        )?;
    }
    if !cols.iter().any(|c| c == "trigger_role_id") {
        tx.execute_batch(
            "ALTER TABLE automation ADD COLUMN trigger_role_id BIGINT REFERENCES automation_role(id) \
                 ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED;",
        )?;
    }
    Ok(())
}

/// v115: `automation.trigger_task_path`, `trigger_task_script_program`, `trigger_task_script_args` and
/// `trigger_task_script_timeout_minutes`, and `automation.trigger_task_kind` admits `file` and `script`
/// beside `fixed`.
///
/// **Each part only where it is not there yet.** A store whose automation table was created in the live
/// shape already has them. The kind is widened as v108 widened `trigger_when_kind`: kept in a column of
/// its own while the column is dropped and added again.
fn let_a_trigger_read_or_write_its_task(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let cols = column_names(tx, "automation")?;
    for (name, decl) in [
        ("trigger_task_path", "TEXT"),
        ("trigger_task_script_program", "TEXT"),
        ("trigger_task_script_args", "TEXT NOT NULL DEFAULT ''"),
        ("trigger_task_script_timeout_minutes", "BIGINT"),
    ] {
        if !cols.iter().any(|c| c == name) {
            tx.execute_batch(&format!("ALTER TABLE automation ADD COLUMN {name} {decl};"))?;
        }
    }
    let table: String =
        tx.query_row("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'automation'", [], |r| r.get(0))?;
    if table.contains("trigger_task_kind IN ('fixed', 'file', 'script')") {
        return Ok(());
    }
    tx.execute_batch(
        "ALTER TABLE automation ADD COLUMN trigger_task_kind_kept TEXT;
         UPDATE automation SET trigger_task_kind_kept = trigger_task_kind;
         ALTER TABLE automation DROP COLUMN trigger_task_kind;
         ALTER TABLE automation ADD COLUMN trigger_task_kind TEXT \
             CHECK(trigger_task_kind IN ('fixed', 'file', 'script'));
         UPDATE automation SET trigger_task_kind = trigger_task_kind_kept;
         ALTER TABLE automation DROP COLUMN trigger_task_kind_kept;",
    )?;
    Ok(())
}

/// v114: `automation.trigger_script_program`, `trigger_script_args` and
/// `trigger_script_timeout_minutes`, and `automation.trigger_when_kind` admits `script` beside `every`,
/// `idle` and `tasks`.
///
/// **Each part only where it is not there yet.** A store whose automation table was created in the live
/// shape already has them. The kind is widened as v108 widened it: kept in a column of its own while
/// the column is dropped and added again.
fn let_a_trigger_ask_a_script(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let cols = column_names(tx, "automation")?;
    for (name, decl) in [
        ("trigger_script_program", "TEXT"),
        ("trigger_script_args", "TEXT NOT NULL DEFAULT ''"),
        ("trigger_script_timeout_minutes", "BIGINT"),
    ] {
        if !cols.iter().any(|c| c == name) {
            tx.execute_batch(&format!("ALTER TABLE automation ADD COLUMN {name} {decl};"))?;
        }
    }
    let table: String =
        tx.query_row("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'automation'", [], |r| r.get(0))?;
    if table.contains("trigger_when_kind IN ('every', 'idle', 'tasks', 'script')") {
        return Ok(());
    }
    tx.execute_batch(
        "ALTER TABLE automation ADD COLUMN trigger_when_kind_kept TEXT;
         UPDATE automation SET trigger_when_kind_kept = trigger_when_kind;
         ALTER TABLE automation DROP COLUMN trigger_when_kind;
         ALTER TABLE automation ADD COLUMN trigger_when_kind TEXT \
             CHECK(trigger_when_kind IN ('every', 'idle', 'tasks', 'script'));
         UPDATE automation SET trigger_when_kind = trigger_when_kind_kept;
         ALTER TABLE automation DROP COLUMN trigger_when_kind_kept;",
    )?;
    Ok(())
}

/// v111: `automation.trigger_condition_filter` and `trigger_condition_below`, and
/// `automation.trigger_when_kind` admits `tasks` beside `every` and `idle`.
///
/// **Each part only where it is not there yet.** A store whose automation table was created in the live
/// shape already has them. The kind is widened as v108 widened it: kept in a column of its own while
/// the column is dropped and added again.
fn let_a_trigger_look_at_the_tasks(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let cols = column_names(tx, "automation")?;
    for (name, decl) in [("trigger_condition_filter", "TEXT"), ("trigger_condition_below", "BIGINT")] {
        if !cols.iter().any(|c| c == name) {
            tx.execute_batch(&format!("ALTER TABLE automation ADD COLUMN {name} {decl};"))?;
        }
    }
    let table: String =
        tx.query_row("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'automation'", [], |r| r.get(0))?;
    if table.contains("trigger_when_kind IN ('every', 'idle', 'tasks')") {
        return Ok(());
    }
    tx.execute_batch(
        "ALTER TABLE automation ADD COLUMN trigger_when_kind_kept TEXT;
         UPDATE automation SET trigger_when_kind_kept = trigger_when_kind;
         ALTER TABLE automation DROP COLUMN trigger_when_kind;
         ALTER TABLE automation ADD COLUMN trigger_when_kind TEXT \
             CHECK(trigger_when_kind IN ('every', 'idle', 'tasks'));
         UPDATE automation SET trigger_when_kind = trigger_when_kind_kept;
         ALTER TABLE automation DROP COLUMN trigger_when_kind_kept;",
    )?;
    Ok(())
}

/// v108: `automation.trigger_when_kind` admits `idle` beside `every`.
///
/// **Rewritten only where the column does not admit it yet.** A store whose automation table was
/// created in the live shape already has it right. SQLite cannot change a column's constraint in place,
/// and the table is not rebuilt (v106's reason), so the kinds are kept in a column of their own while
/// the column is dropped and added again.
fn let_a_trigger_wait_for_idle(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let table: String =
        tx.query_row("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'automation'", [], |r| r.get(0))?;
    if table.contains("trigger_when_kind IN ('every', 'idle')") {
        return Ok(());
    }
    tx.execute_batch(
        "ALTER TABLE automation ADD COLUMN trigger_when_kind_kept TEXT;
         UPDATE automation SET trigger_when_kind_kept = trigger_when_kind;
         ALTER TABLE automation DROP COLUMN trigger_when_kind;
         ALTER TABLE automation ADD COLUMN trigger_when_kind TEXT \
             CHECK(trigger_when_kind IN ('every', 'idle'));
         UPDATE automation SET trigger_when_kind = trigger_when_kind_kept;
         ALTER TABLE automation DROP COLUMN trigger_when_kind_kept;",
    )?;
    Ok(())
}

/// v109: `automation.stopped` — a person stopped the automation, so it starts no new round.
///
/// **Appended only where missing**, v68's guard and for v53's reason.
fn let_a_person_stop_an_automation(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation")?.iter().any(|c| c == "stopped") {
        tx.execute_batch(
            "ALTER TABLE automation ADD COLUMN stopped BOOLEAN NOT NULL DEFAULT 0 CHECK(stopped IN (0, 1));",
        )?;
    }
    Ok(())
}

/// v113: `automation.waits_for_task_since` — since when Amenbo has been waiting for a task to start a
/// run of the automation on.
///
/// **Appended only where missing**, v68's guard and for v53's reason. It is nullable with no default but
/// NULL, so `ALTER TABLE` adds it as it stands.
fn let_amenbo_wait_for_a_task(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation")?.iter().any(|c| c == "waits_for_task_since") {
        tx.execute_batch(
            "ALTER TABLE automation ADD COLUMN waits_for_task_since TEXT CHECK(waits_for_task_since GLOB \
             '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z');",
        )?;
    }
    Ok(())
}

/// v112: `automation_run_task.incident_task_id`, the task a failed round was filed as.
///
/// **Appended only where missing**, v68's guard and for v53's reason. The key may be added by
/// `ALTER TABLE` because the column has no default but NULL.
fn let_a_round_name_its_incident(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_run_task")?.iter().any(|c| c == "incident_task_id") {
        tx.execute_batch(
            "ALTER TABLE automation_run_task ADD COLUMN incident_task_id BIGINT REFERENCES task(id) \
                 ON DELETE SET NULL ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED;",
        )?;
    }
    Ok(())
}

/// v110: `automation_run_def.roles`, the roles whose round starts at a run's copy of a step, and
/// `automation_run_task.role_id`, the role a round is worked under.
///
/// **Appended only where missing**, v68's guard and for v53's reason. `roles` is added as v102 added
/// `automation_version.roles` — `''` by default, then `[]` on every row already there.
fn let_a_run_go_round_by_role(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_run_def")?.iter().any(|c| c == "roles") {
        tx.execute_batch("ALTER TABLE automation_run_def ADD COLUMN roles TEXT NOT NULL DEFAULT '';")?;
    }
    tx.execute_batch("UPDATE automation_run_def SET roles = '[]' WHERE roles = '';")?;
    if !column_names(tx, "automation_run_task")?.iter().any(|c| c == "role_id") {
        tx.execute_batch(
            "ALTER TABLE automation_run_task ADD COLUMN role_id BIGINT REFERENCES automation_role(id) \
             ON DELETE SET NULL ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED;",
        )?;
    }
    Ok(())
}

/// v107: `automation.trigger_when_kind`, `trigger_every_minutes`, `trigger_task_kind`,
/// `trigger_task_title`, `trigger_task_notes` and `trigger_next_at` — the trigger of an automation.
///
/// **Appended only where missing**, v68's guard and for v53's reason. Every one is nullable with no
/// default but NULL, so `ALTER TABLE` adds it as it stands.
fn let_an_automation_carry_a_trigger(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let cols = column_names(tx, "automation")?;
    let wanted: [(&str, &str); 6] = [
        ("trigger_when_kind", "TEXT CHECK(trigger_when_kind IN ('every'))"),
        ("trigger_every_minutes", "BIGINT"),
        ("trigger_task_kind", "TEXT CHECK(trigger_task_kind IN ('fixed'))"),
        ("trigger_task_title", "TEXT"),
        ("trigger_task_notes", "TEXT"),
        (
            "trigger_next_at",
            "TEXT CHECK(trigger_next_at GLOB \
             '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')",
        ),
    ];
    for (name, decl) in wanted {
        if !cols.iter().any(|c| c == name) {
            tx.execute_batch(&format!("ALTER TABLE automation ADD COLUMN {name} {decl};"))?;
        }
    }
    Ok(())
}

/// v106: `automation.max_concurrent_runs` becomes `NOT NULL DEFAULT 1`, from 1 up to 4 — `NULL` (no
/// limit) becomes `1`, and a number past 4 becomes 4.
///
/// **Rewritten only where the column still admits `NULL`.** A store whose automation table was created
/// in the live shape already has it right. SQLite cannot change a column's constraint in place, and the
/// table is not rebuilt (`automation_run` and `automation_placement` reference it with `RESTRICT`), so
/// the numbers are kept in a column of their own while the column is dropped and added again.
fn cap_the_runs_side_by_side(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let required: bool = tx.query_row(
        "SELECT \"notnull\" FROM pragma_table_info('automation') WHERE name = 'max_concurrent_runs'",
        [],
        |r| r.get(0),
    )?;
    if required {
        return Ok(());
    }
    tx.execute_batch(
        "ALTER TABLE automation ADD COLUMN max_concurrent_runs_kept BIGINT;
         UPDATE automation SET max_concurrent_runs_kept = MIN(COALESCE(max_concurrent_runs, 1), 4);
         ALTER TABLE automation DROP COLUMN max_concurrent_runs;
         ALTER TABLE automation ADD COLUMN max_concurrent_runs BIGINT NOT NULL DEFAULT 1 \
             CHECK(max_concurrent_runs >= 1 AND max_concurrent_runs <= 4);
         UPDATE automation SET max_concurrent_runs = max_concurrent_runs_kept;
         ALTER TABLE automation DROP COLUMN max_concurrent_runs_kept;",
    )?;
    Ok(())
}

/// v105: `automation.export_only`, set on every automation the store already holds.
///
/// **Appended only where missing**, v68's guard and for v53's reason. The rows are marked only in the
/// pass that adds the column, so a run that finds it already there leaves every row as it stands.
fn keep_the_old_automations_for_export(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if column_names(tx, "automation")?.iter().any(|c| c == "export_only") {
        return Ok(());
    }
    tx.execute_batch(
        "ALTER TABLE automation ADD COLUMN export_only BOOLEAN NOT NULL DEFAULT 0 \
             CHECK(export_only IN (0, 1));
         UPDATE automation SET export_only = 1;",
    )?;
    Ok(())
}

/// v104: `automation.failures_to_kind` and `automation.failures_to_role_id`, where a failed round of the
/// automation is filed.
///
/// **Appended only where missing**, v68's guard and for v53's reason. The key may be added by
/// `ALTER TABLE` because the column has no default but NULL.
fn let_an_automation_name_where_failures_go(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let cols = column_names(tx, "automation")?;
    if !cols.iter().any(|c| c == "failures_to_kind") {
        tx.execute_batch(
            "ALTER TABLE automation ADD COLUMN failures_to_kind TEXT \
                 CHECK(failures_to_kind IN ('human', 'role'));",
        )?;
    }
    if !cols.iter().any(|c| c == "failures_to_role_id") {
        tx.execute_batch(
            "ALTER TABLE automation ADD COLUMN failures_to_role_id BIGINT REFERENCES automation_role(id) \
                 ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED;",
        )?;
    }
    Ok(())
}

/// v103: `task.role_id`, the role a task is worked under.
///
/// **Appended only where it is missing**, v68's guard and for v53's reason. The key may be added by
/// `ALTER TABLE` because the column has no default but NULL.
fn let_a_task_name_its_role(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "task")?.iter().any(|c| c == "role_id") {
        tx.execute_batch(
            "ALTER TABLE task ADD COLUMN role_id BIGINT REFERENCES automation_role(id) \
                 ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED;",
        )?;
    }
    Ok(())
}

/// v102: `automation_role` and `automation_version.roles`.
///
/// **The table is laid down here in frozen text** as well as by genesis, for the reason v53's are, and
/// **the column is appended only where it is missing**, v68's guard and for v53's reason. Every version
/// already saved is given `[]`, the empty list its rows are read as.
fn give_the_automations_roles(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    tx.execute_batch(AUTOMATION_ROLE_TABLE)?;
    if !column_names(tx, "automation_version")?.iter().any(|c| c == "roles") {
        tx.execute_batch("ALTER TABLE automation_version ADD COLUMN roles TEXT NOT NULL DEFAULT '';")?;
    }
    tx.execute_batch("UPDATE automation_version SET roles = '[]' WHERE roles = '';")?;
    Ok(())
}

/// The table v102 lays down — frozen text, like every step's.
const AUTOMATION_ROLE_TABLE: &str = r"
CREATE TABLE IF NOT EXISTS automation_role (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    automation_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    name TEXT NOT NULL DEFAULT '',
    icon TEXT,
    entry_placement_id BIGINT REFERENCES automation_placement(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    agent TEXT,
    model TEXT,
    order_key TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
";

/// v101: `automation_run_def.action_id` and `automation_run_def.one_at_a_time`, copied from the
/// placement's action at launch.
///
/// **Added, not rebuilt**, with v99's guard: each is appended only where it is missing.
fn copy_the_action_into_a_run(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let columns = column_names(tx, "automation_run_def")?;
    if !columns.iter().any(|c| c == "action_id") {
        tx.execute_batch("ALTER TABLE automation_run_def ADD COLUMN action_id BIGINT;")?;
    }
    if !columns.iter().any(|c| c == "one_at_a_time") {
        tx.execute_batch(
            "ALTER TABLE automation_run_def ADD COLUMN one_at_a_time BOOLEAN NOT NULL DEFAULT 0 \
             CHECK(one_at_a_time IN (0, 1));",
        )?;
    }
    Ok(())
}

/// v100: `automation_action.one_at_a_time`, and the same column on `automation_action_version`, which
/// copies it when the action is saved.
///
/// **Added, not rebuilt**, with v99's guard: each is appended only where it is missing.
fn let_an_action_take_one_run_at_a_time(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    for table in ["automation_action", "automation_action_version"] {
        if !column_names(tx, table)?.iter().any(|c| c == "one_at_a_time") {
            tx.execute_batch(&format!(
                "ALTER TABLE {table} ADD COLUMN one_at_a_time BOOLEAN NOT NULL DEFAULT 0 \
                 CHECK(one_at_a_time IN (0, 1));"
            ))?;
        }
    }
    Ok(())
}

/// v99: `task.start_at` and `task.due_at`, the instant halves of the start and the due date
/// (`AMB-D-1082`).
///
/// **Added, not rebuilt.** The `CHECK` that refuses a row filling both `start_on` and `start_at` sits
/// on the new column's own declaration, where SQLite lets it name the other column — so it reaches an
/// existing store through `ALTER TABLE … ADD COLUMN`, and the rebuild a table constraint would need is
/// closed here for the reason [`admit_rejected_task_status`] gives: other tables reference `task`.
///
/// **Appended only where it is missing**, v68's guard.
fn give_the_task_dates_a_time(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let columns = column_names(tx, "task")?;
    let has = |column: &str| columns.iter().any(|c| c == column);
    if !has("start_at") {
        tx.execute_batch(
            "ALTER TABLE task ADD COLUMN start_at TEXT \
             CHECK(start_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z') \
             CHECK(start_on IS NULL OR start_at IS NULL);",
        )?;
    }
    if !has("due_at") {
        tx.execute_batch(
            "ALTER TABLE task ADD COLUMN due_at TEXT \
             CHECK(due_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z') \
             CHECK(due_on IS NULL OR due_at IS NULL);",
        )?;
    }
    Ok(())
}

/// v98: `automation.allow_concurrent_runs` becomes `automation.max_concurrent_runs` — `NULL` where the
/// flag was on, `1` where it was off.
///
/// **Appended only where it is missing, and the flag dropped only where it is there**, v68's guard and
/// v80's. The column is dropped in place, not by rebuilding the table: `automation_run` and
/// `automation_placement` reference `automation` with `RESTRICT`.
fn count_the_runs_side_by_side(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let columns = column_names(tx, "automation")?;
    let has = |column: &str| columns.iter().any(|c| c == column);
    if !has("max_concurrent_runs") {
        tx.execute_batch(
            "ALTER TABLE automation ADD COLUMN max_concurrent_runs BIGINT \
             CHECK(max_concurrent_runs IS NULL OR max_concurrent_runs >= 1);",
        )?;
    }
    if has("allow_concurrent_runs") {
        tx.execute_batch(
            "UPDATE automation SET max_concurrent_runs = CASE allow_concurrent_runs WHEN 0 THEN 1 ELSE NULL END;
             ALTER TABLE automation DROP COLUMN allow_concurrent_runs;",
        )?;
    }
    Ok(())
}

/// v97: `automation.allow_concurrent_runs` — whether a run may start while another run of the
/// automation is still going.
///
/// **Appended only where it is missing**, v68's guard and for v53's reason: a store raised from before
/// the automation tables were created has them created in the live shape, column and all.
fn let_the_automations_run_side_by_side(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation")?.iter().any(|c| c == "allow_concurrent_runs") {
        tx.execute_batch(
            "ALTER TABLE automation ADD COLUMN allow_concurrent_runs BOOLEAN NOT NULL DEFAULT 1 \
             CHECK(allow_concurrent_runs IN (0, 1));",
        )?;
    }
    Ok(())
}

/// v96: `stdout_tail` and `stderr_tail` on `automation_run_step` become `output_tail` (`AMB-D-1016`).
///
/// **Each step's two tails are joined, stdout's first**, a line break between them where stdout's did
/// not end in one. The escape sequences an older build kept stay in.
///
/// **Appended only where it is missing, and the two dropped only where they are there**, v68's guard
/// and v80's.
fn put_the_tails_of_a_script_together(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let columns = column_names(tx, "automation_run_step")?;
    let has = |column: &str| columns.iter().any(|c| c == column);
    if !has("output_tail") {
        tx.execute_batch("ALTER TABLE automation_run_step ADD COLUMN output_tail TEXT NOT NULL DEFAULT '';")?;
    }
    if has("stdout_tail") && has("stderr_tail") {
        tx.execute_batch(
            "UPDATE automation_run_step
                SET output_tail = stdout_tail
                    || CASE WHEN stdout_tail <> '' AND stderr_tail <> '' AND substr(stdout_tail, -1) <> char(10)
                            THEN char(10) ELSE '' END
                    || stderr_tail
              WHERE stdout_tail <> '' OR stderr_tail <> '';",
        )?;
    }
    for column in ["stdout_tail", "stderr_tail"] {
        if has(column) {
            tx.execute_batch(&format!("ALTER TABLE automation_run_step DROP COLUMN {column};"))?;
        }
    }
    Ok(())
}

/// v95: `automation_run.stopped_reason` admits `failed_check`, and `automation_run.stopped_detail` holds
/// what such a run did not pass ([`crate::model::AutomationStoppedReason::FailedCheck`]).
///
/// **The `CHECK` is widened by v69's procedure, copied rather than called** — the reasons
/// [`admit_rejected_task_status`] gives at length — and **the column is appended only where it is
/// missing**, v68's guard and for v53's reason.
fn admit_the_run_that_failed_the_check(ctx: &Ctx<'_>) -> Result<()> {
    /// The closed set as every store from v69 on declares it — frozen text, like every step's.
    const NARROW: &str = "CHECK(stopped_reason IN ('crashed', 'max_times', 'no_agent', 'no_input', \
                          'no_way_on', 'halted', 'left_task_open'))";
    /// The same set with the reason this step admits.
    const WIDE: &str = "CHECK(stopped_reason IN ('crashed', 'max_times', 'no_agent', 'no_input', \
                        'no_way_on', 'halted', 'left_task_open', 'failed_check'))";

    let declared: String = ctx.tx.query_row(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'automation_run'",
        [],
        |r| r.get(0),
    )?;
    let already_wide =
        declared.contains(WIDE) || (!declared.contains(NARROW) && declared.contains("'failed_check'"));
    if !already_wide {
        if !declared.contains(NARROW) {
            return Err(super::StoreEngineError::UnrecognisedDdl {
                table: "automation_run",
                expected: NARROW,
            });
        }
        let widened = declared.replace(NARROW, WIDE);

        let before = column_names(ctx.tx, "automation_run")?;
        ctx.tx.execute_batch("PRAGMA writable_schema = ON;")?;
        let wrote = ctx.tx.execute(
            "UPDATE sqlite_master SET sql = ?1 WHERE type = 'table' AND name = 'automation_run'",
            [&widened],
        );
        // `RESET` both shuts the door and drops the connection's parsed schema, so the very next
        // statement sees the widened `CHECK` instead of the one this connection read at open.
        ctx.tx.execute_batch("PRAGMA writable_schema = RESET;")?;
        wrote?;
        let after = column_names(ctx.tx, "automation_run")?;
        if before != after {
            return Err(super::StoreEngineError::UnrecognisedDdl {
                table: "automation_run",
                expected: NARROW,
            });
        }
    }
    if !column_names(ctx.tx, "automation_run")?.iter().any(|c| c == "stopped_detail") {
        ctx.tx.execute_batch("ALTER TABLE automation_run ADD COLUMN stopped_detail TEXT;")?;
    }
    Ok(())
}

/// v94: what every automation, and every action a person wrote, already holds is saved as its version 1,
/// and every placement on such an action is pointed at it — so a store that arrives here has nothing
/// left unsaved.
///
/// **Each copy is built the way [`crate::ops::automation::action_version_add`] and
/// [`crate::ops::automation::version_add`] build theirs** — the same rows in the same order, each its own
/// record under its own id (`AMB-D-961`) — but read from the columns as they stand at v93, in frozen
/// text, rather than through the model. A built-in gets no version (`AMB-D-1000`).
///
/// **The placements are pointed before the automations are copied**, so each automation's copy carries
/// version 1 on them. An action or an automation that already has a version 1 is left as it is.
fn save_what_is_there_as_version_one(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let now = crate::time::Timestamp::now().to_rfc3339_z();

    let actions = ids_and_entries(
        tx,
        "SELECT id, entry_step_id FROM automation_action a \
         WHERE builtin IS NULL \
           AND NOT EXISTS (SELECT 1 FROM automation_action_version v WHERE v.action_id = a.id AND v.version = 1) \
         ORDER BY id",
    )?;
    for (action, entry_step) in actions {
        let steps =
            json_rows(tx, STEPS_OF, [action])?.into_iter().map(fold_script).collect::<Result<Vec<_>>>()?;
        let mut exits = json_rows(tx, EXITS_OF, rusqlite::params!["action", action])?;
        let mut ports = json_rows(tx, PORTS_OF, rusqlite::params!["action", action, "in"])?;
        for step in &steps {
            let step = row_id(step);
            exits.extend(json_rows(tx, EXITS_OF, rusqlite::params!["step", step])?);
            ports.extend(json_rows(tx, PORTS_OF, rusqlite::params!["step", step, "in"])?);
        }
        for exit in &exits {
            ports.extend(json_rows(tx, PORTS_OF, rusqlite::params!["exit", row_id(exit), "out"])?);
        }
        let cfgs = json_rows(tx, CFGS_OF, rusqlite::params!["action", action])?;
        let edges = json_rows(tx, EDGES_OF, rusqlite::params!["action", action])?;
        let wires = json_rows(tx, WIRES_OF, rusqlite::params!["action", action])?;
        tx.execute(
            "INSERT INTO automation_action_version (action_id, version, entry_step_id, steps, exits, ports, \
                 cfgs, edges, wires, created_at, updated_at) \
             VALUES (?1, 1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
            rusqlite::params![
                action,
                entry_step,
                json_text(steps),
                json_text(exits),
                json_text(ports),
                json_text(cfgs),
                json_text(edges),
                json_text(wires),
                now,
            ],
        )?;
    }

    tx.execute_batch(
        "UPDATE automation_placement SET version = 1 \
         WHERE version IS NULL \
           AND action_id IN (SELECT id FROM automation_action WHERE builtin IS NULL);",
    )?;

    let automations = ids_and_entries(
        tx,
        "SELECT id, entry_placement_id FROM automation a \
         WHERE NOT EXISTS (SELECT 1 FROM automation_version v WHERE v.automation_id = a.id AND v.version = 1) \
         ORDER BY id",
    )?;
    for (automation, entry_placement) in automations {
        let placements = json_rows(tx, PLACEMENTS_OF, [automation])?;
        let mut cfgs = Vec::new();
        let mut placement_steps = Vec::new();
        for placement in &placements {
            let placement = row_id(placement);
            cfgs.extend(json_rows(tx, CFGS_OF, rusqlite::params!["placement", placement])?);
            placement_steps.extend(json_rows(tx, PLACEMENT_STEPS_OF, [placement])?);
        }
        let edges = json_rows(tx, EDGES_OF, rusqlite::params!["automation", automation])?;
        let wires = json_rows(tx, WIRES_OF, rusqlite::params!["automation", automation])?;
        tx.execute(
            "INSERT INTO automation_version (automation_id, version, entry_placement_id, placements, cfgs, \
                 placement_steps, edges, wires, created_at, updated_at) \
             VALUES (?1, 1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
            rusqlite::params![
                automation,
                entry_placement,
                json_text(placements),
                json_text(cfgs),
                json_text(placement_steps),
                json_text(edges),
                json_text(wires),
                now,
            ],
        )?;
    }
    Ok(())
}

/// What v94 reads each kind of row with — the columns as they stand at v93, in the order the read side
/// lists them. Frozen text, like every step's. A setting's kind is the one value whose stored word is
/// not the model's (`taskfilter` against `task_filter`), so it is renamed on the way out.
const STEPS_OF: &str = "SELECT id, action_id, name, prompt, builtin, script_program, script_args, \
     script_timeout_minutes, interactive, work_dir_ref, report_to_task, show_history, show_notes, \
     show_decisions, show_comments, order_key, created_at, updated_at \
     FROM automation_action_step WHERE action_id = ?1 ORDER BY order_key, id";
const EXITS_OF: &str = "SELECT id, owner_kind, owner_id, name, order_key, created_at, updated_at \
     FROM automation_exit WHERE owner_kind = ?1 AND owner_id = ?2 ORDER BY order_key, id";
const PORTS_OF: &str = "SELECT id, owner_kind, owner_id, direction, name, kind, required, order_key, \
     created_at, updated_at \
     FROM automation_port WHERE owner_kind = ?1 AND owner_id = ?2 AND direction = ?3 ORDER BY order_key, id";
const CFGS_OF: &str = "SELECT id, owner_kind, owner_id, name, \
     CASE kind WHEN 'taskfilter' THEN 'task_filter' ELSE kind END AS kind, required, options, value, \
     order_key, created_at, updated_at \
     FROM automation_cfg WHERE owner_kind = ?1 AND owner_id = ?2 ORDER BY order_key, id";
const EDGES_OF: &str = "SELECT id, owner_kind, owner_id, from_id, exit_id, to_id, ends, exit_to_id, \
     max_times, order_key, created_at, updated_at \
     FROM automation_edge WHERE owner_kind = ?1 AND owner_id = ?2 ORDER BY order_key, id";
const WIRES_OF: &str = "SELECT id, owner_kind, owner_id, from_id, from_exit_id, from_port_id, to_id, \
     to_port_id, created_at, updated_at \
     FROM automation_wire WHERE owner_kind = ?1 AND owner_id = ?2 ORDER BY id";
const PLACEMENTS_OF: &str = "SELECT id, automation_id, action_id, version, order_key, created_at, updated_at \
     FROM automation_placement WHERE automation_id = ?1 ORDER BY order_key, id";
const PLACEMENT_STEPS_OF: &str = "SELECT id, placement_id, step_id, agent, model, created_at, updated_at \
     FROM automation_placement_step WHERE placement_id = ?1 ORDER BY id";

/// The columns among those that hold a boolean, which the copy writes as `true` or `false` as the model
/// does, not as the 0 or 1 the store keeps.
const BOOLEAN_COLUMNS: [&str; 7] = [
    "interactive",
    "report_to_task",
    "show_history",
    "show_notes",
    "show_decisions",
    "show_comments",
    "required",
];

/// Each row `sql` answers, as a JSON object keyed by its column names.
fn json_rows(
    tx: &Transaction<'_>,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<serde_json::Map<String, serde_json::Value>>> {
    use rusqlite::types::ValueRef;
    let mut stmt = tx.prepare(sql)?;
    let names: Vec<String> = stmt.column_names().map(String::from).collect();
    let rows = stmt
        .query_map(params, |r| {
            let mut row = serde_json::Map::new();
            for (i, name) in names.iter().enumerate() {
                let value = match r.get_ref(i)? {
                    ValueRef::Null => serde_json::Value::Null,
                    ValueRef::Integer(n) if BOOLEAN_COLUMNS.contains(&name.as_str()) => {
                        serde_json::Value::Bool(n != 0)
                    }
                    ValueRef::Integer(n) => serde_json::Value::from(n),
                    ValueRef::Real(f) => serde_json::Value::from(f),
                    ValueRef::Text(_) | ValueRef::Blob(_) => serde_json::Value::String(r.get(i)?),
                };
                row.insert(name.clone(), value);
            }
            Ok(row)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// A step's three script columns folded into the one `script` field the model writes — `null` where the
/// step names no program. Arguments that are not a JSON list are refused rather than guessed at.
fn fold_script(
    mut step: serde_json::Map<String, serde_json::Value>,
) -> Result<serde_json::Map<String, serde_json::Value>> {
    let program = step.remove("script_program").unwrap_or_default();
    let args = step.remove("script_args").unwrap_or_default();
    let timeout_minutes = step.remove("script_timeout_minutes").unwrap_or_default();
    let script = if program.is_null() {
        serde_json::Value::Null
    } else {
        let args = match args.as_str().unwrap_or_default() {
            "" => serde_json::Value::Array(Vec::new()),
            json => serde_json::from_str::<Vec<String>>(json)
                .map(serde_json::Value::from)
                .map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(6, rusqlite::types::Type::Text, Box::new(e))
                })?,
        };
        serde_json::json!({ "program": program, "args": args, "timeout_minutes": timeout_minutes })
    };
    step.insert("script".to_string(), script);
    Ok(step)
}

/// The `id` of a row [`json_rows`] read.
fn row_id(row: &serde_json::Map<String, serde_json::Value>) -> i64 {
    row.get("id").and_then(serde_json::Value::as_i64).unwrap_or_default()
}

/// Rows as the JSON text a version keeps them in.
fn json_text(rows: Vec<serde_json::Map<String, serde_json::Value>>) -> String {
    serde_json::Value::Array(rows.into_iter().map(serde_json::Value::Object).collect()).to_string()
}

/// `(id, entry)` for each row `sql` answers.
fn ids_and_entries(tx: &Transaction<'_>, sql: &str) -> Result<Vec<(i64, Option<i64>)>> {
    let mut stmt = tx.prepare(sql)?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// v93: `automation_version` and `automation_run_def.automation_version` — the saved versions of an
/// automation, and which of them a run's copy was taken from.
///
/// **The table is laid down here in frozen text** as well as by genesis, for the reason v53's are, and
/// **the column is appended only where it is missing**, v68's guard and for v53's reason. The copies
/// already there are left at NULL. A table genesis laid down from today's registry has no
/// `entry_placement_id`, which v94 to v131 still write, so it is appended there until v132 drops it.
fn give_the_automations_versions(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    tx.execute_batch(AUTOMATION_VERSION_TABLE)?;
    if !column_names(tx, "automation_version")?.iter().any(|c| c == "entry_placement_id") {
        tx.execute_batch("ALTER TABLE automation_version ADD COLUMN entry_placement_id BIGINT;")?;
    }
    if !column_names(tx, "automation_run_def")?.iter().any(|c| c == "automation_version") {
        tx.execute_batch("ALTER TABLE automation_run_def ADD COLUMN automation_version BIGINT;")?;
    }
    Ok(())
}

/// The table v93 lays down — frozen text, like every step's.
const AUTOMATION_VERSION_TABLE: &str = r"
CREATE TABLE IF NOT EXISTS automation_version (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    automation_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    version BIGINT NOT NULL DEFAULT 0,
    entry_placement_id BIGINT,
    placements TEXT NOT NULL DEFAULT '',
    cfgs TEXT NOT NULL DEFAULT '',
    placement_steps TEXT NOT NULL DEFAULT '',
    edges TEXT NOT NULL DEFAULT '',
    wires TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    UNIQUE (automation_id, version)
);
";

/// v92: `automation_action_version` and `automation_placement.version` — the saved versions of an action
/// a person wrote, and which of them a placement stands on.
///
/// **The table is laid down here in frozen text** as well as by genesis, for the reason v53's are, and
/// **the column is appended only where it is missing**, v68's guard and for v53's reason. The placements
/// already there are left at NULL.
fn give_the_actions_versions(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    tx.execute_batch(ACTION_VERSION_TABLE)?;
    if !column_names(tx, "automation_placement")?.iter().any(|c| c == "version") {
        tx.execute_batch("ALTER TABLE automation_placement ADD COLUMN version BIGINT;")?;
    }
    Ok(())
}

/// The table v92 lays down — frozen text, like every step's.
const ACTION_VERSION_TABLE: &str = r"
CREATE TABLE IF NOT EXISTS automation_action_version (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    action_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_action(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    version BIGINT NOT NULL DEFAULT 0,
    entry_step_id BIGINT,
    steps TEXT NOT NULL DEFAULT '',
    exits TEXT NOT NULL DEFAULT '',
    ports TEXT NOT NULL DEFAULT '',
    cfgs TEXT NOT NULL DEFAULT '',
    edges TEXT NOT NULL DEFAULT '',
    wires TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    UNIQUE (action_id, version)
);
";

/// v91: `automation_run_def.placement_id`, `automation_run_def.step_id` and
/// `automation_placement_step.step_id` lose their `REFERENCES` (`AMB-D-1015`).
///
/// **v9's procedure, copied rather than called.** `automation_run_step.run_def_id` references
/// `automation_run_def`, so the table cannot be rebuilt; only its declaration is rewritten, and the
/// column list is read back before and after.
///
/// **A column with no foreign key is left as it is** — a store born from a registry that already
/// declares it plain. The clause is matched in either spelling a store can carry: as written, and with
/// the parent quoted, which is how v54's `RENAME TO` wrote `automation_step` back as
/// `"automation_action_step"`. Anything else is refused rather than guessed at.
fn keep_the_ids_a_run_was_copied_from(ctx: &Ctx<'_>) -> Result<()> {
    /// Each column as the stores that reach this step declare it, and as it is declared from here on —
    /// frozen text, like every step's.
    const COLUMNS: [(&str, &str, &str, &str); 3] = [
        (
            "automation_placement_step",
            "step_id",
            "step_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_action_step(id) ON DELETE RESTRICT \
             ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED",
            "step_id BIGINT NOT NULL DEFAULT 0",
        ),
        (
            "automation_run_def",
            "placement_id",
            "placement_id BIGINT REFERENCES automation_placement(id) ON DELETE SET NULL \
             ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED",
            "placement_id BIGINT",
        ),
        (
            "automation_run_def",
            "step_id",
            "step_id BIGINT REFERENCES automation_action_step(id) ON DELETE SET NULL \
             ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED",
            "step_id BIGINT",
        ),
    ];

    for (table, column, bound, plain) in COLUMNS {
        let keyed: i64 = ctx.tx.query_row(
            "SELECT COUNT(*) FROM pragma_foreign_key_list(?1) WHERE \"from\" = ?2",
            [table, column],
            |r| r.get(0),
        )?;
        if keyed == 0 {
            continue;
        }
        let declared: String = ctx.tx.query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |r| r.get(0),
        )?;
        let quoted = bound.replacen("REFERENCES automation_action_step(", "REFERENCES \"automation_action_step\"(", 1);
        let starts_a_column = |at: usize| declared[..at].ends_with(|c: char| c.is_whitespace() || c == ',');
        let Some((at, len)) = [bound, quoted.as_str()]
            .into_iter()
            .find_map(|spelt| declared.find(spelt).filter(|&at| starts_a_column(at)).map(|at| (at, spelt.len())))
        else {
            return Err(super::StoreEngineError::UnrecognisedDdl { table, expected: bound });
        };
        let loosened = format!("{}{plain}{}", &declared[..at], &declared[at + len..]);

        let before = column_names(ctx.tx, table)?;
        ctx.tx.execute_batch("PRAGMA writable_schema = ON;")?;
        let wrote = ctx.tx.execute(
            "UPDATE sqlite_master SET sql = ?1 WHERE type = 'table' AND name = ?2",
            [loosened.as_str(), table],
        );
        // `RESET` both shuts the door and drops the connection's parsed schema, so the next column
        // reads the declaration this one left.
        ctx.tx.execute_batch("PRAGMA writable_schema = RESET;")?;
        wrote?;
        let after = column_names(ctx.tx, table)?;
        if before != after {
            return Err(super::StoreEngineError::UnrecognisedDdl { table, expected: bound });
        }
    }
    Ok(())
}

/// v90: `stdout_tail` and `stderr_tail` on `automation_run_step` — the last of what a script step wrote
/// to its standard output and its standard error (`AMB-D-1016`).
///
/// **Each column is appended only where it is missing**, v68's guard and for v53's reason. The rows
/// already there are left at `''`.
fn keep_the_tails_of_a_script(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let columns = column_names(tx, "automation_run_step")?;
    for column in ["stdout_tail", "stderr_tail"] {
        if !columns.iter().any(|c| c == column) {
            tx.execute_batch(&format!(
                "ALTER TABLE automation_run_step ADD COLUMN {column} TEXT NOT NULL DEFAULT '';"
            ))?;
        }
    }
    Ok(())
}

/// v89: `script_program`, `script_args` and `script_timeout_minutes` on `automation_action_step` and
/// `automation_run_def` — the script a step is (`AMB-D-1016`).
///
/// **Each column is appended only where it is missing**, v68's guard and for v53's reason. The rows
/// already there are left as no script: NULL, `''` and NULL.
fn give_the_steps_a_script(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    for table in ["automation_action_step", "automation_run_def"] {
        let columns = column_names(tx, table)?;
        for (column, ddl) in [
            ("script_program", "TEXT"),
            ("script_args", "TEXT NOT NULL DEFAULT ''"),
            ("script_timeout_minutes", "BIGINT"),
        ] {
            if !columns.iter().any(|c| c == column) {
                tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {ddl};"))?;
            }
        }
    }
    Ok(())
}

/// v88: `automation_run.pause_kind` — which of the two pauses a paused run stopped at (`AMB-D-1015`).
///
/// **Appended only where it is missing**, v68's guard and for v53's reason. **Every run already paused
/// stopped at the end of an action**, as far as anything after this reads it: which pause it was is
/// not written anywhere, and that one is picked up again from the snapshot the run already has.
fn say_which_pause_a_run_stopped_at(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_run")?.iter().any(|c| c == "pause_kind") {
        tx.execute_batch(
            "ALTER TABLE automation_run ADD COLUMN pause_kind TEXT \
             CHECK(pause_kind IN ('end_of_action', 'before_next_task'));
             UPDATE automation_run SET pause_kind = 'end_of_action' WHERE status = 'paused';",
        )?;
    }
    Ok(())
}

/// v87: `automation_run.pause_before_next_task` — a run asked to pause before it takes its next task
/// (`AMB-D-1009`).
///
/// **Appended only where it is missing**, v68's guard and for v53's reason: a store raised from before
/// the automation tables were created has them created in the live shape, column and all.
fn give_the_runs_a_pause_before_next_task(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_run")?.iter().any(|c| c == "pause_before_next_task") {
        tx.execute_batch(
            "ALTER TABLE automation_run ADD COLUMN pause_before_next_task BOOLEAN NOT NULL DEFAULT 0 \
                 CHECK(pause_before_next_task IN (0, 1));",
        )?;
    }
    Ok(())
}

/// v86: `automation_action.draft` — whether an action made on the spot is still being written
/// (`AMB-D-1005`).
///
/// **Appended only where it is missing**, v68's guard and for v53's reason: a store raised from before
/// the automation tables were created has them created in the live shape, column and all.
fn give_the_actions_a_draft_flag(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_action")?.iter().any(|c| c == "draft") {
        tx.execute_batch(
            "ALTER TABLE automation_action ADD COLUMN draft BOOLEAN NOT NULL DEFAULT 0 CHECK(draft IN (0, 1));",
        )?;
    }
    Ok(())
}

/// v85: `automation_action.builtin_version` and `automation_run_def.builtin_version` — which version of a
/// built-in's definition its rows were written from (`AMB-D-1000`).
///
/// **Appended only where it is missing**, v68's guard and for v53's reason. **Every built-in already
/// written is version 1**: no build before this one gave a built-in a version, so each was written from
/// the one definition there was — the one this build calls 1. An action a person wrote, and a copy of a
/// step an agent carries out, are left with none.
fn give_the_builtins_a_version(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    for table in ["automation_action", "automation_run_def"] {
        if !column_names(tx, table)?.iter().any(|c| c == "builtin_version") {
            tx.execute_batch(&format!(
                "ALTER TABLE {table} ADD COLUMN builtin_version BIGINT;
                 UPDATE {table} SET builtin_version = 1 WHERE builtin IS NOT NULL;"
            ))?;
        }
    }
    Ok(())
}

/// v82: `automation_run.acknowledged_by_kind` — who said they had seen a failed run, a person or their
/// AI (`AMB-D-989`).
///
/// **Appended only where it is missing**, v68's guard and for v53's reason. **Every mark already there
/// is a person's**: until this build the only way to set one was the button in the app, which a person
/// presses. A run nobody acknowledged is left with nobody.
fn say_who_acknowledged_a_failure(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_run")?.iter().any(|c| c == "acknowledged_by_kind") {
        tx.execute_batch(
            "ALTER TABLE automation_run ADD COLUMN acknowledged_by_kind TEXT \
             CHECK(acknowledged_by_kind IN ('human', 'ai'));
             UPDATE automation_run SET acknowledged_by_kind = 'human' WHERE acknowledged_at IS NOT NULL;",
        )?;
    }
    Ok(())
}

/// v81: the built-ins that take and file a task stop saying "run" and "ready" in English in the middle
/// of their Japanese, and use the Japanese words every other screen says them in (`AMB-D-988`).
///
/// **A built-in's words are rows**, written once when its library action is laid down, and the screen
/// finds the language to draw one in by looking the stored word up in the Japanese dictionary
/// (`auto.bi.*`). So each word is rewritten where it was stored: what the action does, in its note; and
/// the choice that makes the filed task depend on the run's own, in the choices the library action
/// offers, in the answer a placement gave, and in a run's copy of both.
///
/// **Only the built-ins' own rows are touched.** A person may have rewritten the note, and a person's
/// action may offer a choice spelled the same; those are theirs. The note moves only where it still says
/// exactly what the build wrote, and the rows are found through the action's `builtin` key.
///
/// **The words are frozen text**, like every step's: the constants the build carries move on, these do
/// not. None of them has a quote or a backslash in it, so the one `REPLACE` reaches it at every depth of
/// JSON it sits in.
fn say_run_and_ready_in_the_screens_words(ctx: &Ctx<'_>) -> Result<()> {
    const TAKE_DOES_WAS: &str = "絞り込みに合う未着手で ready のタスクを並び順どおりに探し、先頭から予約して進行中にする";
    const TAKE_DOES_NOW: &str = "絞り込みに合い、着手できる未着手のタスクを並び順どおりに探し、先頭から予約して進行中にする";
    const MAKE_DOES_WAS: &str =
        "受け取ったタイトルと本文で、タスクを1件起票する。設定で、起票と同時に進行中にし、この run で扱える";
    const MAKE_DOES_NOW: &str =
        "受け取ったタイトルと本文で、タスクを1件起票する。設定で、起票と同時に進行中にし、この実行で扱える";
    const RUNS_TASK_WAS: &str = "この run が扱っているタスク";
    const RUNS_TASK_NOW: &str = "この実行が扱っているタスク";
    let tx = ctx.tx;
    for (builtin, was, now) in [("take_task", TAKE_DOES_WAS, TAKE_DOES_NOW), ("make_task", MAKE_DOES_WAS, MAKE_DOES_NOW)] {
        tx.execute(
            "UPDATE automation_action SET note = ?3 WHERE builtin = ?1 AND note = ?2",
            rusqlite::params![builtin, was, now],
        )?;
    }
    tx.execute(
        "UPDATE automation_cfg SET options = REPLACE(options, ?1, ?2), value = REPLACE(value, ?1, ?2)
         WHERE name = '依存させる相手'
           AND ((owner_kind = 'action'
                 AND owner_id IN (SELECT id FROM automation_action WHERE builtin = 'make_task'))
             OR (owner_kind = 'placement'
                 AND owner_id IN (SELECT p.id FROM automation_placement p
                                  JOIN automation_action a ON a.id = p.action_id
                                  WHERE a.builtin = 'make_task')))",
        rusqlite::params![RUNS_TASK_WAS, RUNS_TASK_NOW],
    )?;
    tx.execute(
        "UPDATE automation_run_def SET cfg = REPLACE(cfg, ?1, ?2) WHERE builtin = 'make_task'",
        rusqlite::params![RUNS_TASK_WAS, RUNS_TASK_NOW],
    )?;
    Ok(())
}

/// v80: `automation_run.handed`, the text v77 kept on a run for an agent's step to be told at launch,
/// goes. No entry reads a text any more (`AMB-D-981`): a launch has written `None` since, and the step
/// that told it is gone, so a text a run launched before that still keeps would never be read.
///
/// **Dropped only where it is there**, the guard v77 appended it under, turned round.
fn forget_the_text_a_run_was_handed(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if column_names(tx, "automation_run")?.iter().any(|c| c == "handed") {
        tx.execute_batch("ALTER TABLE automation_run DROP COLUMN handed;")?;
    }
    Ok(())
}

/// v79: the task a run whose entry files one starts by filing — its title, notes and classification, as
/// a person handed them over at launch (`AMB-D-970`).
///
/// **Appended only where it is missing**, v68's guard and for v53's reason.
fn let_a_run_be_handed_a_task_to_file(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_run")?.iter().any(|c| c == "handed_task") {
        tx.execute_batch("ALTER TABLE automation_run ADD COLUMN handed_task TEXT;")?;
    }
    Ok(())
}

/// v78: the axis a library action splits by, for the built-in whose ways out are an axis's values
/// (`AMB-D-972`).
///
/// **Appended only where it is missing**, v68's guard and for v53's reason.
fn name_the_axis_a_split_splits_by(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_action")?.iter().any(|c| c == "builtin_dimension_id") {
        tx.execute_batch(
            "ALTER TABLE automation_action ADD COLUMN builtin_dimension_id BIGINT REFERENCES dimension(id) \
                 ON DELETE SET NULL ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED;",
        )?;
    }
    Ok(())
}

/// v77: a run carries what a person handed over when launching it (`AMB-D-970`) — the text on
/// `automation_run.handed`, and the files as attachments hanging off the run, which is a sixth kind
/// `attachment.target_type` admits.
///
/// **Nothing is seeded.** No run before this one was handed anything, so the column is empty on every
/// row already written and no attachment hangs off a run.
///
/// **Two writes, one step, because they are one meaning**: the text without the files would be half of
/// what the launch hands over. The column is appended only where it is missing (v68's guard), and the
/// `CHECK` is rewritten in place by v50's procedure, copied rather than called.
fn let_a_run_be_handed_things(ctx: &Ctx<'_>) -> Result<()> {
    /// The `target_type` set as every store from v50 to v76 declares it — frozen text.
    const NARROW: &str = "CHECK(target_type IN ('', 'task', 'decision', 'task_comment', \
         'decision_comment', 'automation_run_step'))";
    /// The same set with the run a handed file hangs off.
    const WIDE: &str = "CHECK(target_type IN ('', 'task', 'decision', 'task_comment', \
         'decision_comment', 'automation_run_step', 'automation_run'))";

    let tx = ctx.tx;
    if !column_names(tx, "automation_run")?.iter().any(|c| c == "handed") {
        tx.execute_batch("ALTER TABLE automation_run ADD COLUMN handed TEXT;")?;
    }

    let declared: String = tx.query_row(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'attachment'",
        [],
        |r| r.get(0),
    )?;
    if declared.contains(WIDE) {
        return Ok(());
    }
    if !declared.contains(NARROW) {
        return Err(super::StoreEngineError::UnrecognisedDdl { table: "attachment", expected: NARROW });
    }
    let widened = declared.replace(NARROW, WIDE);

    let before = column_names(tx, "attachment")?;
    tx.execute_batch("PRAGMA writable_schema = ON;")?;
    let wrote = tx.execute(
        "UPDATE sqlite_master SET sql = ?1 WHERE type = 'table' AND name = 'attachment'",
        [&widened],
    );
    // `RESET` both shuts the door and drops the connection's parsed schema, so the next statement sees
    // the widened `CHECK` instead of the one this connection read at open.
    tx.execute_batch("PRAGMA writable_schema = RESET;")?;
    wrote?;
    let after = column_names(tx, "attachment")?;
    if before != after {
        return Err(super::StoreEngineError::UnrecognisedDdl { table: "attachment", expected: NARROW });
    }
    Ok(())
}

/// v76: `automation_exit.name` is declared NOT NULL (`AMB-T-5548`).
///
/// v74 named every way out, and nothing has written one without a name since: the model has held the
/// name as a name from then on, and only the column still admitted none. This closes the column.
///
/// **A row still without a name is named first**, in v74's words and by v74's rule — the done way
/// out's name, or that name with its row id after it where its owner already has one — so that the
/// constraint holds of every row it is declared over. None is expected; the statement is what makes
/// "none" a fact rather than a hope.
///
/// **v69's procedure, copied rather than called**: the column's declaration is rewritten where
/// `sqlite_master` holds it, the connection's parsed schema is dropped, and the columns are read back
/// to be sure nothing else moved. A store born from a registry that already declares the column NOT
/// NULL is left as it is.
fn hold_every_way_out_to_its_name(ctx: &Ctx<'_>) -> Result<()> {
    /// The column as every store from v61 to v75 declares it — frozen text, like every step's.
    const LOOSE: &str = "    name TEXT,\n";
    /// The same column, closed.
    const TIGHT: &str = "    name TEXT NOT NULL DEFAULT '',\n";

    let declared: String = ctx.tx.query_row(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'automation_exit'",
        [],
        |r| r.get(0),
    )?;
    if declared.contains(TIGHT) {
        return Ok(());
    }
    if !declared.contains(LOOSE) {
        return Err(super::StoreEngineError::UnrecognisedDdl { table: "automation_exit", expected: LOOSE });
    }
    ctx.tx.execute_batch(
        "UPDATE automation_exit SET name = '完了'
          WHERE name IS NULL
            AND NOT EXISTS (SELECT 1 FROM automation_exit o
                             WHERE o.owner_kind = automation_exit.owner_kind
                               AND o.owner_id = automation_exit.owner_id
                               AND o.name = '完了');
         UPDATE automation_exit SET name = '完了 (' || id || ')' WHERE name IS NULL;",
    )?;
    let closed = declared.replacen(LOOSE, TIGHT, 1);

    let before = column_names(ctx.tx, "automation_exit")?;
    ctx.tx.execute_batch("PRAGMA writable_schema = ON;")?;
    let wrote = ctx.tx.execute(
        "UPDATE sqlite_master SET sql = ?1 WHERE type = 'table' AND name = 'automation_exit'",
        [&closed],
    );
    // `RESET` both shuts the door and drops the connection's parsed schema, so the very next
    // statement sees the column closed instead of the one this connection read at open.
    ctx.tx.execute_batch("PRAGMA writable_schema = RESET;")?;
    wrote?;
    let after = column_names(ctx.tx, "automation_exit")?;
    if before != after {
        return Err(super::StoreEngineError::UnrecognisedDdl { table: "automation_exit", expected: LOOSE });
    }
    Ok(())
}

/// v75: an action that has steps has an entry (`AMB-T-5533`).
///
/// Adding and deleting a step keep an entry on an action from `AMB-T-5517` on — the first step added
/// becomes it, and deleting it hands it to the first of the steps left. An action written before that
/// can still hold steps and no entry, and such an action is refused only at launch. This gives each one
/// the step the lists show first: the lowest order key, the lower row id where two keys tie, so every
/// device that runs it on the same rows lands on the same step. An action with no step keeps no entry,
/// and one with an entry keeps it.
///
/// **The entries it gives go on the change feed with the step**, as v74's names do ([`run`]): the
/// Viewer's carrier sends those actions the way it sends any write's.
fn enter_each_action_at_its_first_step(ctx: &Ctx<'_>) -> Result<()> {
    ctx.tx.execute_batch(
        "UPDATE automation_action
            SET entry_step_id = (SELECT s.id FROM automation_action_step s
                                  WHERE s.action_id = automation_action.id
                                  ORDER BY s.order_key, s.id LIMIT 1)
          WHERE entry_step_id IS NULL
            AND EXISTS (SELECT 1 FROM automation_action_step s
                         WHERE s.action_id = automation_action.id);",
    )?;
    Ok(())
}

/// v74: no way out goes without a name (`AMB-T-5516`).
///
/// Every step and every action was born with an unnamed way out, which a picture drew blank on its line
/// and read as "the only one" even beside others. Each of them now carries the name a new owner is
/// born with ([`crate::model::DONE_EXIT`]), and so does each unnamed way out in a run's copy of a step
/// (`automation_run_def.exits`), so that a run already under way finds the name its built-ins and a
/// `step-done` with no `--exit` now look for.
///
/// **A name already taken on the same owner is not taken twice.** Names are unique within an owner,
/// so where someone had already given that name to another of its ways out, the unnamed one
/// takes it with its row id after it, in brackets, instead.
///
/// Spelled as frozen text, as every step's is: the name is written here, not read from the constant.
///
/// **The rows it names go on the change feed with the step** ([`run`]), so the Viewer's carrier sends
/// them the way it sends any write's.
fn name_the_unnamed_ways_out(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    tx.execute_batch(
        "UPDATE automation_exit SET name = '完了'
          WHERE name IS NULL
            AND NOT EXISTS (SELECT 1 FROM automation_exit o
                             WHERE o.owner_kind = automation_exit.owner_kind
                               AND o.owner_id = automation_exit.owner_id
                               AND o.name = '完了');
         UPDATE automation_exit SET name = '完了 (' || id || ')' WHERE name IS NULL;",
    )?;

    let mut copies: Vec<(i64, String)> = Vec::new();
    {
        let mut stmt = tx.prepare("SELECT id, exits FROM automation_run_def")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        for row in rows {
            copies.push(row?);
        }
    }
    for (def_id, exits) in copies {
        let Ok(mut exits) = serde_json::from_str::<Vec<serde_json::Value>>(&exits) else { continue };
        let taken = exits.iter().any(|e| e.get("name").and_then(|n| n.as_str()) == Some("完了"));
        let mut changed = false;
        for exit in exits.iter_mut() {
            let unnamed = exit.get("name").is_none_or(serde_json::Value::is_null);
            if !unnamed {
                continue;
            }
            let name = match (taken, exit.get("id").and_then(|i| i.as_i64())) {
                (true, Some(id)) => format!("完了 ({id})"),
                _ => "完了".to_string(),
            };
            if let Some(map) = exit.as_object_mut() {
                map.insert("name".to_string(), serde_json::Value::from(name));
                changed = true;
            }
        }
        if changed {
            tx.execute(
                "UPDATE automation_run_def SET exits = ?1 WHERE id = ?2",
                rusqlite::params![serde_json::Value::Array(exits).to_string(), def_id],
            )?;
        }
    }
    Ok(())
}

/// v73: the built-in that takes a task names its choice that does not wait after the way out it leaves by
/// in the word the screens now use for a way out, where it used the word they used before.
///
/// **A built-in's words are rows**, written once when its library action is laid down, and the screen
/// finds the language to draw one in by looking the stored word up in the Japanese dictionary
/// (`auto.bi.*`). So the word is rewritten wherever it was stored: in the choices the library action
/// offers, in the answer a placement gave, and in a run's copy of both — a run that has ended still draws
/// its settings.
///
/// **Only the built-in's own rows are touched.** A person's action may offer a choice spelled the same,
/// and that one is theirs; the rows are found through the action's `builtin` key.
///
/// **The words are frozen text**, like every step's: the constant the build carries moves on, this does
/// not. Neither word has a quote or a backslash in it, so the one `REPLACE` reaches it at every depth of
/// JSON it sits in.
fn rename_the_choice_that_goes_on(ctx: &Ctx<'_>) -> Result<()> {
    const WAS: &str = "待たずに終了条件「着手できるタスクが無い」へ進む";
    const NOW: &str = "待たずに出口「着手できるタスクが無い」へ進む";
    ctx.tx.execute(
        "UPDATE automation_cfg SET options = REPLACE(options, ?1, ?2), value = REPLACE(value, ?1, ?2)
         WHERE name = '着手できるタスクが無いとき'
           AND ((owner_kind = 'action'
                 AND owner_id IN (SELECT id FROM automation_action WHERE builtin = 'take_task'))
             OR (owner_kind = 'placement'
                 AND owner_id IN (SELECT p.id FROM automation_placement p
                                  JOIN automation_action a ON a.id = p.action_id
                                  WHERE a.builtin = 'take_task')))",
        rusqlite::params![WAS, NOW],
    )?;
    ctx.tx.execute(
        "UPDATE automation_run_def SET cfg = REPLACE(cfg, ?1, ?2) WHERE builtin = 'take_task'",
        rusqlite::params![WAS, NOW],
    )?;
    Ok(())
}

/// v71: `automation_run_step.report_withheld` — the step was built to carry its report onto the task, and
/// the task was closed by then, so the report stayed on the run alone (`AMB-D-963`).
///
/// **Off on every row already written.** A build before this one kept such a report off the task and
/// said nothing, so there is nothing to seed from; the `0` the declaration carries is what those rows read.
///
/// **Appended only where it is missing**, v68's guard and for v53's reason.
fn record_the_withheld_report(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_run_step")?.iter().any(|c| c == "report_withheld") {
        tx.execute_batch(
            "ALTER TABLE automation_run_step ADD COLUMN report_withheld BOOLEAN NOT NULL DEFAULT 0 \
                 CHECK(report_withheld IN (0, 1));",
        )?;
    }
    Ok(())
}

/// v72: the one switch that handed a step the task it is on (`show_task`) becomes three — its notes
/// (`show_notes`), the decisions linked to it (`show_decisions`) and its comments (`show_comments`) —
/// on the library step and a run's copy of it.
///
/// **Each of the three takes the value the one switch had**, so a step is handed exactly what it was
/// handed before: `show_task` is renamed to `show_notes`, and the two new columns are written from it.
///
/// **Each column is changed only where it needs to be**, v70's guard and for v53's reason. A table
/// genesis created complete on a store that predates it has the three columns already, and v70 has
/// appended a `show_task` beside them; that one is dropped, and there are no rows to carry over.
fn split_the_task_handed_to_the_steps(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    for table in ["automation_action_step", "automation_run_def"] {
        let has = |name: &str| -> Result<bool> { Ok(column_names(tx, table)?.iter().any(|c| c == name)) };
        match (has("show_task")?, has("show_notes")?) {
            (true, false) => {
                tx.execute_batch(&format!("ALTER TABLE {table} RENAME COLUMN show_task TO show_notes;"))?
            }
            (true, true) => tx.execute_batch(&format!("ALTER TABLE {table} DROP COLUMN show_task;"))?,
            (false, false) => tx.execute_batch(&format!(
                "ALTER TABLE {table} ADD COLUMN show_notes BOOLEAN NOT NULL DEFAULT 0 \
                     CHECK(show_notes IN (0, 1));
                 UPDATE {table} SET show_notes = 1;"
            ))?,
            (false, true) => {}
        }
        for column in ["show_decisions", "show_comments"] {
            if !has(column)? {
                tx.execute_batch(&format!(
                    "ALTER TABLE {table} ADD COLUMN {column} BOOLEAN NOT NULL DEFAULT 0 \
                         CHECK({column} IN (0, 1));
                     UPDATE {table} SET {column} = show_notes;"
                ))?;
            }
        }
    }
    Ok(())
}

/// v70: the switch that hands a step the task it is on — its notes, the decisions linked to it and its
/// comments — on the library step and a run's copy of it (`AMB-D-965`).
///
/// **On, on every row already written.** The product default is on, and a step written before this
/// build was never asked, so it reads as a step that was left where it starts. The `0` in the
/// declaration is the not-yet-written sentinel every flag carries, which is why the rows are written
/// after the column is added rather than by its default.
///
/// **Each column is appended only where it is missing**, v68's guard and for v53's reason. A table
/// genesis created complete on a store that predates it has no rows, so there is nothing to turn on.
fn hand_the_task_to_the_steps(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    for table in ["automation_action_step", "automation_run_def"] {
        if !column_names(tx, table)?.iter().any(|c| c == "show_task") {
            tx.execute_batch(&format!(
                "ALTER TABLE {table} ADD COLUMN show_task BOOLEAN NOT NULL DEFAULT 0 \
                     CHECK(show_task IN (0, 1));
                 UPDATE {table} SET show_task = 1;"
            ))?;
        }
    }
    Ok(())
}

/// v69: `automation_run.stopped_reason` admits `left_task_open` (`AMB-D-967`).
///
/// A run that goes on — to its next task, or to its end — with the task it took still in progress is
/// failed with a reason of its own ([`crate::model::AutomationStoppedReason::LeftTaskOpen`]). The value
/// is new with this build, so no row can be carrying it and nothing is written to the rows.
///
/// **This is v52's procedure, copied rather than called** — the reasons [`admit_rejected_task_status`]
/// gives at length.
fn admit_the_run_that_left_its_task_open(ctx: &Ctx<'_>) -> Result<()> {
    /// The closed set as every store from v60 on declares it — frozen text, like every step's.
    const NARROW: &str = "CHECK(stopped_reason IN ('crashed', 'max_times', 'no_agent', 'no_input', \
                          'no_way_on', 'halted'))";
    /// The same set with the reason this step admits.
    const WIDE: &str = "CHECK(stopped_reason IN ('crashed', 'max_times', 'no_agent', 'no_input', \
                        'no_way_on', 'halted', 'left_task_open'))";

    let declared: String = ctx.tx.query_row(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'automation_run'",
        [],
        |r| r.get(0),
    )?;
    if declared.contains(WIDE) || (!declared.contains(NARROW) && declared.contains("'left_task_open'")) {
        // Already wide: a store born from a registry that carries the value, stamped back to an
        // earlier version. What is read is the value, not this step's own spelling of the set.
        return Ok(());
    }
    if !declared.contains(NARROW) {
        return Err(super::StoreEngineError::UnrecognisedDdl {
            table: "automation_run",
            expected: NARROW,
        });
    }
    let widened = declared.replace(NARROW, WIDE);

    let before = column_names(ctx.tx, "automation_run")?;
    ctx.tx.execute_batch("PRAGMA writable_schema = ON;")?;
    let wrote = ctx.tx.execute(
        "UPDATE sqlite_master SET sql = ?1 WHERE type = 'table' AND name = 'automation_run'",
        [&widened],
    );
    // `RESET` both shuts the door and drops the connection's parsed schema, so the very next
    // statement sees the widened `CHECK` instead of the one this connection read at open.
    ctx.tx.execute_batch("PRAGMA writable_schema = RESET;")?;
    wrote?;
    let after = column_names(ctx.tx, "automation_run")?;
    if before != after {
        return Err(super::StoreEngineError::UnrecognisedDdl {
            table: "automation_run",
            expected: NARROW,
        });
    }
    Ok(())
}

/// v68: the column that marks a built-in, on the library action, the step and a run's copy of it.
///
/// **Each column is appended only where it is missing**, v53's guard and for its reason: the three
/// tables arrived after the oldest store this build opens, so genesis creates them complete — column
/// and all — on a store that predates them, before this chain runs.
fn mark_the_builtins(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    for table in ["automation_action", "automation_action_step", "automation_run_def"] {
        if !column_names(tx, table)?.iter().any(|c| c == "builtin") {
            tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN builtin TEXT;"))?;
        }
    }
    Ok(())
}

/// v66: a run's copy of a step holds what follows each of its ways out, and the copy the run starts at
/// is marked (`AMB-D-961`).
///
/// A run read the edges live while it moved — what follows a way out, which of the action's ways out a
/// line inside it returns to, and where the run starts. A launch now resolves them into the copies:
/// each way out in `automation_run_def.exits` carries the line walked after it (`then`) and the action's
/// way out it returns to (`returns_to`), and `entry` marks the copy the run starts at.
///
/// **Only a run that can still open a step is filled**, `running` or `paused`, for v63's reason: a run
/// that has ended opens nothing, and today's picture is not the one it ran with.
///
/// **What is filled is today's picture**, followed the way a launch follows it: the line inside the
/// action, and — where that returns to one of the action's ways out — the automation's line from that
/// way out on the placement, going on to the step the next placement's action opens first. A build that
/// can write v62 already refuses to edit a definition a run is using, so today's picture is the one the
/// run launched with.
///
/// **The column is appended only where it is missing**, v53's guard and for its reason.
fn copy_the_lines_into_the_run(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    if !column_names(tx, "automation_run_def")?.iter().any(|c| c == "entry") {
        tx.execute_batch(
            "ALTER TABLE automation_run_def ADD COLUMN entry BOOLEAN NOT NULL DEFAULT 0 CHECK(entry IN (0, 1));",
        )?;
    }
    let mut copies: Vec<(i64, i64, i64, i64, String)> = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT d.id, r.automation_id, d.placement_id, d.step_id, d.exits FROM automation_run_def d
               JOIN automation_run r ON r.id = d.run_id
              WHERE r.status IN ('running', 'paused')
                AND d.placement_id IS NOT NULL AND d.step_id IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
        for row in rows {
            copies.push(row?);
        }
    }
    // (id, ends, to_id, exit_to_id, max_times) of the line one box's way out has on one picture.
    type Line = (i64, String, Option<i64>, Option<i64>, Option<i64>);
    let line_for = |owner_kind: &str, from_id: i64, exit_id: i64| -> Result<Option<Line>> {
        Ok(tx
            .query_row(
                "SELECT id, ends, to_id, exit_to_id, max_times FROM automation_edge
                  WHERE owner_kind = ?1 AND from_id = ?2 AND exit_id = ?3 ORDER BY id LIMIT 1",
                rusqlite::params![owner_kind, from_id, exit_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?)
    };
    // The step one placement's action opens first.
    let opens_first = |placement_id: i64| -> Result<Option<i64>> {
        Ok(tx
            .query_row(
                "SELECT a.entry_step_id FROM automation_placement p
                   JOIN automation_action a ON a.id = p.action_id WHERE p.id = ?1",
                rusqlite::params![placement_id],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten())
    };
    let kept = |picture: &str, from_id: i64, exit_id: i64, line: &Line, placement: Option<i64>, step: Option<i64>| {
        serde_json::json!({
            "edge_id": line.0,
            "picture": picture,
            "from_id": from_id,
            "exit_id": exit_id,
            "ends": line.1,
            "placement_id": placement,
            "step_id": step,
            "max_times": line.4,
        })
    };
    for (def_id, automation_id, placement_id, step_id, exits) in copies {
        let Ok(mut exits) = serde_json::from_str::<Vec<serde_json::Value>>(&exits) else { continue };
        let mut changed = false;
        for exit in exits.iter_mut() {
            let Some(map) = exit.as_object_mut() else { continue };
            if map.contains_key("then") || map.contains_key("returns_to") {
                continue;
            }
            let Some(exit_id) = map.get("id").and_then(|i| i.as_i64()) else { continue };
            let Some(inner) = line_for("action", step_id, exit_id)? else { continue };
            let (then, returns_to) = if inner.1 != "exit" {
                let (placement, step) = match (inner.1.as_str(), inner.2) {
                    ("go", Some(to)) => (Some(placement_id), Some(to)),
                    _ => (None, None),
                };
                (Some(kept("action", step_id, exit_id, &inner, placement, step)), None)
            } else {
                let Some(action_exit) = inner.3 else { continue };
                let then = match line_for("automation", placement_id, action_exit)? {
                    Some(outer) if outer.1 != "exit" => {
                        let (placement, step) = match (outer.1.as_str(), outer.2) {
                            ("go", Some(to)) => (Some(to), opens_first(to)?),
                            _ => (None, None),
                        };
                        Some(kept("automation", placement_id, action_exit, &outer, placement, step))
                    }
                    _ => None,
                };
                (then, Some(action_exit))
            };
            if let Some(then) = then {
                map.insert("then".to_string(), then);
            }
            if let Some(returns_to) = returns_to {
                map.insert("returns_to".to_string(), serde_json::Value::from(returns_to));
            }
            changed = true;
        }
        if changed {
            tx.execute(
                "UPDATE automation_run_def SET exits = ?1 WHERE id = ?2",
                rusqlite::params![serde_json::Value::Array(exits).to_string(), def_id],
            )?;
        }
        let entry: Option<i64> = tx
            .query_row(
                "SELECT entry_placement_id FROM automation WHERE id = ?1",
                rusqlite::params![automation_id],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten();
        if entry == Some(placement_id) && opens_first(placement_id)? == Some(step_id) {
            tx.execute("UPDATE automation_run_def SET entry = 1 WHERE id = ?1", rusqlite::params![def_id])?;
        }
    }
    Ok(())
}

/// v63: a run's copy of a step holds the wires joined to each of its inputs (`AMB-D-961`).
///
/// A run read the wires live while it moved, the one part of the definition it did not copy at launch.
/// A launch now resolves them into `automation_run_def.ins` — each input carries the step outputs wired
/// into it — and opening a step reads only that.
///
/// **Only a run that can still open a step is filled**, `running` or `paused`. A run that has ended
/// opens nothing, and the wires standing today are not the ones it ran with, so writing them in would
/// make its copy say something that was never true. Those copies keep inputs with nothing wired, which
/// no reader asks of them.
///
/// **What is filled is today's picture**, followed the way a launch follows it: a wire inside the action
/// from one of its steps, or a wire from the action's own input out across the automation to the step
/// behind the far placement's way out. A build that can write v62 already refuses to edit a definition
/// a run is using, so for a run started under it today's picture is the one it launched with.
///
/// **Probed, not bare**: an input that already names its sources was copied by a launch, and is left.
fn copy_the_wires_into_the_run(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let mut copies: Vec<(i64, i64, i64, String)> = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT d.id, d.placement_id, d.step_id, d.ins FROM automation_run_def d
               JOIN automation_run r ON r.id = d.run_id
              WHERE r.status IN ('running', 'paused')
                AND d.placement_id IS NOT NULL AND d.step_id IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        for row in rows {
            copies.push(row?);
        }
    }
    let action_of = |placement_id: i64| -> Result<Option<i64>> {
        Ok(tx
            .query_row(
                "SELECT action_id FROM automation_placement WHERE id = ?1",
                rusqlite::params![placement_id],
                |r| r.get(0),
            )
            .optional()?)
    };
    // (from_id, from_exit_id, from_port_name) of the wires in one picture that end at one port.
    let wires_to = |owner_kind: &str,
                    owner_id: Option<i64>,
                    to_id: i64,
                    port: &str|
     -> Result<Vec<(i64, Option<i64>, String)>> {
        let mut stmt = tx.prepare(
            "SELECT from_id, from_exit_id, from_port_name FROM automation_wire
              WHERE owner_kind = ?1 AND (?2 IS NULL OR owner_id = ?2) AND to_id = ?3 AND to_port_name = ?4
              ORDER BY id",
        )?;
        let rows = stmt.query_map(rusqlite::params![owner_kind, owner_id, to_id, port], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    };
    for (def_id, placement_id, step_id, ins) in copies {
        let Ok(mut ins) = serde_json::from_str::<Vec<serde_json::Value>>(&ins) else { continue };
        let Some(action_id) = action_of(placement_id)? else { continue };
        let mut changed = false;
        for input in ins.iter_mut() {
            let Some(map) = input.as_object_mut() else { continue };
            if map.contains_key("from") {
                continue;
            }
            let Some(name) = map.get("name").and_then(|n| n.as_str()).map(str::to_string) else { continue };
            let mut from = Vec::new();
            for (from_id, exit, port) in wires_to("action", Some(action_id), step_id, &name)? {
                if from_id != 0 {
                    from.push(serde_json::json!({
                        "placement_id": placement_id, "step_id": from_id, "exit_id": exit, "port": port,
                    }));
                    continue;
                }
                for (far_id, far_exit, far_port) in wires_to("automation", None, placement_id, &port)? {
                    let Some(far_action) = action_of(far_id)? else { continue };
                    let inner = wires_to("action", Some(far_action), 0, &far_port)?;
                    for (inner_from, inner_exit, inner_port) in inner {
                        let Some(inner_exit) = inner_exit else { continue };
                        let leaves_by: Option<i64> = tx
                            .query_row(
                                "SELECT ends, exit_to_id FROM automation_edge
                                  WHERE owner_kind = 'action' AND from_id = ?1 AND exit_id = ?2
                                  ORDER BY id LIMIT 1",
                                rusqlite::params![inner_from, inner_exit],
                                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?)),
                            )
                            .optional()?
                            .and_then(|(ends, to)| if ends == "exit" { to } else { None });
                        if leaves_by.is_some() && leaves_by == far_exit {
                            from.push(serde_json::json!({
                                "placement_id": far_id, "step_id": inner_from,
                                "exit_id": inner_exit, "port": inner_port,
                            }));
                        }
                    }
                }
            }
            map.insert("from".to_string(), serde_json::Value::Array(from));
            changed = true;
        }
        if changed {
            tx.execute(
                "UPDATE automation_run_def SET ins = ?1 WHERE id = ?2",
                rusqlite::params![serde_json::Value::Array(ins).to_string(), def_id],
            )?;
        }
    }
    Ok(())
}

/// v62: a way out is keyed, not named (`AMB-D-961`).
///
/// An edge named the way out it hangs on and the way out of the action it returns to, a wire the way out
/// it leaves by, and a run's records the way out a step left by — all by name. So renaming a way out
/// parted every line on it, and the unnamed way out had no name a step could type. Each of them now
/// holds the `automation_exit` row's id, and a run's copy of a step (`automation_run_def.exits`) holds
/// the id beside the name, which is what the run's records are read against.
///
/// **What cannot be keyed goes.** An edge or a wire whose name no way out of its box carries any more
/// was already parted — it decided nothing and carried nothing — and a key has nowhere to point it. An
/// `exit` edge whose action no longer declares the way out it returns to keeps its row with no key, and
/// reads as leaving the action by nothing, which is what it did.
///
/// **A copy whose step is gone keeps its ways out under ids of its own.** Nothing live answers for
/// those names, but the run's records still say which of them a step left by, so each is numbered
/// below zero — an id no row can have — and the records key to that.
///
/// **In a record, no name was two things.** A step that had finished and a value it handed on with no
/// name left by the unnamed way out; a step still running had left by nothing yet. Only `done` and
/// `running` are ever written for a step, so the status says which.
///
/// **Probed, not bare**, table by table: a store born from today's registry has the keys and never had
/// the names, and arrives here with nothing to move.
fn key_the_ways_out(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let has = |table: &str, column: &str| -> Result<bool> {
        Ok(column_names(tx, table)?.iter().any(|c| c == column))
    };

    if has("automation_edge", "exit_name")? {
        if !has("automation_edge", "exit_id")? {
            tx.execute_batch("ALTER TABLE automation_edge ADD COLUMN exit_id BIGINT NOT NULL DEFAULT 0;")?;
        }
        if !has("automation_edge", "exit_to_id")? {
            tx.execute_batch("ALTER TABLE automation_edge ADD COLUMN exit_to_id BIGINT;")?;
        }
        tx.execute_batch(
            "UPDATE automation_edge SET exit_id = COALESCE((
                 SELECT x.id FROM automation_exit x
                   JOIN automation_placement p ON p.action_id = x.owner_id
                  WHERE x.owner_kind = 'action' AND p.id = automation_edge.from_id
                    AND x.name IS automation_edge.exit_name), 0)
              WHERE owner_kind = 'automation';
             UPDATE automation_edge SET exit_id = COALESCE((
                 SELECT x.id FROM automation_exit x
                  WHERE x.owner_kind = 'step' AND x.owner_id = automation_edge.from_id
                    AND x.name IS automation_edge.exit_name), 0)
              WHERE owner_kind = 'action';
             UPDATE automation_edge SET exit_to_id = (
                 SELECT x.id FROM automation_exit x
                  WHERE x.owner_kind = 'action' AND x.owner_id = automation_edge.owner_id
                    AND x.name IS automation_edge.exit_to)
              WHERE ends = 'exit';
             DELETE FROM automation_edge WHERE exit_id = 0;
             ALTER TABLE automation_edge DROP COLUMN exit_name;
             ALTER TABLE automation_edge DROP COLUMN exit_to;",
        )?;
    }

    if has("automation_wire", "from_exit_name")? {
        if !has("automation_wire", "from_exit_id")? {
            tx.execute_batch("ALTER TABLE automation_wire ADD COLUMN from_exit_id BIGINT;")?;
        }
        tx.execute_batch(
            "UPDATE automation_wire SET from_exit_id = (
                 SELECT x.id FROM automation_exit x
                   JOIN automation_placement p ON p.action_id = x.owner_id
                  WHERE x.owner_kind = 'action' AND p.id = automation_wire.from_id
                    AND x.name IS automation_wire.from_exit_name)
              WHERE owner_kind = 'automation';
             UPDATE automation_wire SET from_exit_id = (
                 SELECT x.id FROM automation_exit x
                  WHERE x.owner_kind = 'step' AND x.owner_id = automation_wire.from_id
                    AND x.name IS automation_wire.from_exit_name)
              WHERE owner_kind = 'action' AND from_id <> 0;
             DELETE FROM automation_wire WHERE from_id <> 0 AND from_exit_id IS NULL;
             ALTER TABLE automation_wire DROP COLUMN from_exit_name;",
        )?;
    }

    // The run's copies: an id beside each way out's name, from the live row where the step still has
    // it, and below zero where it does not.
    let mut copies: Vec<(i64, Option<i64>, String)> = Vec::new();
    {
        let mut stmt = tx.prepare("SELECT id, step_id, exits FROM automation_run_def")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        for row in rows {
            copies.push(row?);
        }
    }
    // (copy id, name) → the id the copy now keys that way out by.
    let mut keyed: std::collections::HashMap<(i64, Option<String>), i64> = std::collections::HashMap::new();
    for (def_id, step_id, exits) in copies {
        let Ok(mut exits) = serde_json::from_str::<Vec<serde_json::Value>>(&exits) else { continue };
        let mut changed = false;
        let mut stand_in = -1;
        for exit in exits.iter_mut() {
            let name = exit.get("name").and_then(|n| n.as_str()).map(str::to_string);
            let id = match exit.get("id").and_then(|i| i.as_i64()) {
                Some(id) => id,
                None => {
                    let live: Option<i64> = match step_id {
                        Some(step_id) => tx
                            .query_row(
                                "SELECT id FROM automation_exit \
                                  WHERE owner_kind = 'step' AND owner_id = ?1 AND name IS ?2",
                                rusqlite::params![step_id, name],
                                |r| r.get(0),
                            )
                            .optional()?,
                        None => None,
                    };
                    let id = match live {
                        Some(id) => id,
                        None => {
                            stand_in -= 1;
                            stand_in + 1
                        }
                    };
                    if let Some(map) = exit.as_object_mut() {
                        map.insert("id".to_string(), serde_json::Value::from(id));
                    }
                    changed = true;
                    id
                }
            };
            keyed.insert((def_id, name), id);
        }
        if changed {
            tx.execute(
                "UPDATE automation_run_def SET exits = ?1 WHERE id = ?2",
                rusqlite::params![serde_json::Value::Array(exits).to_string(), def_id],
            )?;
        }
    }

    if has("automation_run_step", "exit_name")? {
        if !has("automation_run_step", "exit_id")? {
            tx.execute_batch("ALTER TABLE automation_run_step ADD COLUMN exit_id BIGINT;")?;
        }
        let mut steps: Vec<(i64, i64, Option<String>)> = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT id, run_def_id, exit_name FROM automation_run_step WHERE status = 'done'",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            for row in rows {
                steps.push(row?);
            }
        }
        for (id, def_id, name) in steps {
            if let Some(exit) = keyed.get(&(def_id, name)) {
                tx.execute(
                    "UPDATE automation_run_step SET exit_id = ?1 WHERE id = ?2",
                    rusqlite::params![exit, id],
                )?;
            }
        }
    }

    if has("automation_run_value", "exit_name")? {
        if !has("automation_run_value", "exit_id")? {
            tx.execute_batch("ALTER TABLE automation_run_value ADD COLUMN exit_id BIGINT;")?;
        }
        let mut values: Vec<(i64, i64, Option<String>)> = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT v.id, s.run_def_id, v.exit_name FROM automation_run_value v
                   JOIN automation_run_step s ON s.id = v.run_step_id
                  WHERE v.direction = 'out' AND (v.exit_name IS NOT NULL OR s.status = 'done')",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            for row in rows {
                values.push(row?);
            }
        }
        for (id, def_id, name) in values {
            if let Some(exit) = keyed.get(&(def_id, name)) {
                tx.execute(
                    "UPDATE automation_run_value SET exit_id = ?1 WHERE id = ?2",
                    rusqlite::params![exit, id],
                )?;
            }
        }
    }

    // The names go last: every read above is from them.
    if has("automation_run_step", "exit_name")? {
        tx.execute_batch("ALTER TABLE automation_run_step DROP COLUMN exit_name;")?;
    }
    if has("automation_run_value", "exit_name")? {
        tx.execute_batch("ALTER TABLE automation_run_value DROP COLUMN exit_name;")?;
    }
    Ok(())
}

/// v65: a port is keyed, not named (`AMB-D-961`) — v62's move, one layer down.
///
/// A wire named the ports at its two ends, a run's copy of a step named each port it declared, a copy's
/// input named the outputs wired into it, and a run's values named the port they went through. So
/// renaming a port parted every wire on it. Each of them now holds the `automation_port` row's id, and
/// a copy (`automation_run_def.exits` and `.ins`) holds the id beside the name, which is what the run's
/// values are read against.
///
/// **Where each end of a wire is read from.** A wire leaving a way out leaves from an output on that way
/// out; one leaving the action itself (`from_id = 0`) hands on an input the action declares. It lands on
/// an input of the box it reaches — on an automation's picture, an input the action standing there
/// declares — or, into the action itself, on an output of the action's way out that the line from the
/// wire's source returns to.
///
/// **What cannot be keyed goes**, v62's rule: a wire whose name no port at that end carries any more was
/// already parted, and carried nothing.
///
/// **A copy whose port is gone keeps it under an id of its own**, below zero, as v62 numbers ways out —
/// the run's values still say which of them they went through.
///
/// **A value put down on a step still running had no way out yet** (v62 left it NULL, to be stamped when
/// the step reported). A value is one output's now, so it takes the way out its port hangs on — the
/// first that declares the name, where two do.
///
/// **Probed, not bare**, for v62's reason.
fn key_the_ports(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let has = |table: &str, column: &str| -> Result<bool> {
        Ok(column_names(tx, table)?.iter().any(|c| c == column))
    };

    if has("automation_wire", "from_port_name")? {
        for column in ["from_port_id", "to_port_id"] {
            if !has("automation_wire", column)? {
                tx.execute_batch(&format!(
                    "ALTER TABLE automation_wire ADD COLUMN {column} BIGINT NOT NULL DEFAULT 0;"
                ))?;
            }
        }
        tx.execute_batch(
            "UPDATE automation_wire SET from_port_id = COALESCE((
                 SELECT p.id FROM automation_port p
                  WHERE p.owner_kind = 'exit' AND p.owner_id = automation_wire.from_exit_id
                    AND p.direction = 'out' AND p.name = automation_wire.from_port_name), 0)
              WHERE from_exit_id IS NOT NULL;
             UPDATE automation_wire SET from_port_id = COALESCE((
                 SELECT p.id FROM automation_port p
                  WHERE p.owner_kind = 'action' AND p.owner_id = automation_wire.owner_id
                    AND p.direction = 'in' AND p.name = automation_wire.from_port_name), 0)
              WHERE owner_kind = 'action' AND from_id = 0;
             UPDATE automation_wire SET to_port_id = COALESCE((
                 SELECT p.id FROM automation_port p
                   JOIN automation_placement pl ON pl.action_id = p.owner_id
                  WHERE p.owner_kind = 'action' AND pl.id = automation_wire.to_id
                    AND p.direction = 'in' AND p.name = automation_wire.to_port_name), 0)
              WHERE owner_kind = 'automation';
             UPDATE automation_wire SET to_port_id = COALESCE((
                 SELECT p.id FROM automation_port p
                  WHERE p.owner_kind = 'step' AND p.owner_id = automation_wire.to_id
                    AND p.direction = 'in' AND p.name = automation_wire.to_port_name), 0)
              WHERE owner_kind = 'action' AND to_id <> 0;
             UPDATE automation_wire SET to_port_id = COALESCE((
                 SELECT p.id FROM automation_port p
                   JOIN automation_edge e ON e.exit_to_id = p.owner_id
                  WHERE p.owner_kind = 'exit' AND p.direction = 'out'
                    AND p.name = automation_wire.to_port_name
                    AND e.owner_kind = 'action' AND e.ends = 'exit'
                    AND e.from_id = automation_wire.from_id
                    AND e.exit_id = automation_wire.from_exit_id), 0)
              WHERE owner_kind = 'action' AND to_id = 0;
             DELETE FROM automation_wire WHERE from_port_id = 0 OR to_port_id = 0;
             ALTER TABLE automation_wire DROP COLUMN from_port_name;
             ALTER TABLE automation_wire DROP COLUMN to_port_name;",
        )?;
    }

    // The run's copies: an id beside every port's name, from the live row where it is still there and
    // below zero where it is not. Read whole first, since an input's sources are keyed against the
    // outputs of other copies of the same run.
    struct Copy {
        id: i64,
        run_id: i64,
        placement_id: Option<i64>,
        step_id: Option<i64>,
        exits: Vec<serde_json::Value>,
        ins: Vec<serde_json::Value>,
    }
    let mut copies: Vec<Copy> = Vec::new();
    {
        let mut stmt =
            tx.prepare("SELECT id, run_id, placement_id, step_id, exits, ins FROM automation_run_def")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        })?;
        for row in rows {
            let (id, run_id, placement_id, step_id, exits, ins) = row?;
            copies.push(Copy {
                id,
                run_id,
                placement_id,
                step_id,
                exits: serde_json::from_str(&exits).unwrap_or_default(),
                ins: serde_json::from_str(&ins).unwrap_or_default(),
            });
        }
    }
    let live_port = |owner_kind: &str, owner_id: i64, direction: &str, name: &str| -> Result<Option<i64>> {
        Ok(tx
            .query_row(
                "SELECT id FROM automation_port \
                  WHERE owner_kind = ?1 AND owner_id = ?2 AND direction = ?3 AND name = ?4",
                rusqlite::params![owner_kind, owner_id, direction, name],
                |r| r.get(0),
            )
            .optional()?)
    };
    // (run, placement, step, way out, output name) → the id a copy keys that output by, for the inputs'
    // sources; (copy, name, way out) → the same, for the values.
    type Source = (i64, Option<i64>, Option<i64>, Option<i64>, String);
    let mut outputs: std::collections::HashMap<Source, i64> = std::collections::HashMap::new();
    let mut stand_in = -1;
    let mut next_stand_in = || {
        stand_in -= 1;
        stand_in + 1
    };
    for copy in copies.iter_mut() {
        for exit in copy.exits.iter_mut() {
            let exit_id = exit.get("id").and_then(|i| i.as_i64());
            let Some(outs) = exit.get_mut("outs").and_then(|o| o.as_array_mut()) else { continue };
            for port in outs.iter_mut() {
                let name = port.get("name").and_then(|n| n.as_str()).unwrap_or_default().to_string();
                let id = match port.get("id").and_then(|i| i.as_i64()) {
                    Some(id) => id,
                    None => {
                        let live = match exit_id {
                            Some(exit_id) if exit_id > 0 => live_port("exit", exit_id, "out", &name)?,
                            _ => None,
                        };
                        let id = live.unwrap_or_else(&mut next_stand_in);
                        if let Some(map) = port.as_object_mut() {
                            map.insert("id".to_string(), serde_json::Value::from(id));
                        }
                        id
                    }
                };
                outputs.insert((copy.run_id, copy.placement_id, copy.step_id, exit_id, name), id);
            }
        }
        for input in copy.ins.iter_mut() {
            if input.get("id").and_then(|i| i.as_i64()).is_some() {
                continue;
            }
            let name = input.get("name").and_then(|n| n.as_str()).unwrap_or_default().to_string();
            let live = match copy.step_id {
                Some(step_id) => live_port("step", step_id, "in", &name)?,
                None => None,
            };
            let id = live.unwrap_or_else(&mut next_stand_in);
            if let Some(map) = input.as_object_mut() {
                map.insert("id".to_string(), serde_json::Value::from(id));
            }
        }
    }
    for copy in copies.iter_mut() {
        let run_id = copy.run_id;
        for input in copy.ins.iter_mut() {
            let Some(from) = input.get_mut("from").and_then(|f| f.as_array_mut()) else { continue };
            let mut keyed = Vec::with_capacity(from.len());
            for mut source in from.drain(..) {
                let Some(map) = source.as_object_mut() else { continue };
                if map.contains_key("port_id") {
                    keyed.push(source);
                    continue;
                }
                let Some(name) = map.remove("port").and_then(|n| n.as_str().map(str::to_string)) else {
                    continue;
                };
                let exit_id = map.get("exit_id").and_then(|v| v.as_i64());
                let key = (
                    run_id,
                    map.get("placement_id").and_then(|v| v.as_i64()),
                    map.get("step_id").and_then(|v| v.as_i64()),
                    exit_id,
                    name.clone(),
                );
                // The copy of the source step keys it; failing that, the way out's live output of the
                // name. An output neither declares could never have been handed on.
                let id = match outputs.get(&key) {
                    Some(id) => Some(*id),
                    None => match exit_id {
                        Some(exit_id) if exit_id > 0 => live_port("exit", exit_id, "out", &name)?,
                        _ => None,
                    },
                };
                if let Some(id) = id {
                    map.insert("port_id".to_string(), serde_json::Value::from(id));
                    keyed.push(source);
                }
            }
            *from = keyed;
        }
        tx.execute(
            "UPDATE automation_run_def SET exits = ?1, ins = ?2 WHERE id = ?3",
            rusqlite::params![
                serde_json::Value::Array(copy.exits.clone()).to_string(),
                serde_json::Value::Array(copy.ins.clone()).to_string(),
                copy.id
            ],
        )?;
    }

    if has("automation_run_value", "name")? {
        if !has("automation_run_value", "port_id")? {
            tx.execute_batch(
                "ALTER TABLE automation_run_value ADD COLUMN port_id BIGINT NOT NULL DEFAULT 0;",
            )?;
        }
        let by_copy: std::collections::HashMap<i64, &Copy> = copies.iter().map(|c| (c.id, c)).collect();
        let mut values: Vec<(i64, i64, String, Option<i64>, String)> = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT v.id, s.run_def_id, v.direction, v.exit_id, v.name FROM automation_run_value v
                   JOIN automation_run_step s ON s.id = v.run_step_id",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
            for row in rows {
                values.push(row?);
            }
        }
        for (id, def_id, direction, exit_id, name) in values {
            let Some(copy) = by_copy.get(&def_id) else { continue };
            let found: Option<(i64, Option<i64>)> = if direction == "in" {
                copy.ins
                    .iter()
                    .find(|p| p.get("name").and_then(|n| n.as_str()) == Some(name.as_str()))
                    .and_then(|p| p.get("id").and_then(|i| i.as_i64()))
                    .map(|port| (port, None))
            } else {
                copy.exits
                    .iter()
                    .filter(|e| exit_id.is_none() || e.get("id").and_then(|i| i.as_i64()) == exit_id)
                    .find_map(|e| {
                        let exit = e.get("id").and_then(|i| i.as_i64());
                        e.get("outs")?
                            .as_array()?
                            .iter()
                            .find(|p| p.get("name").and_then(|n| n.as_str()) == Some(name.as_str()))
                            .and_then(|p| p.get("id").and_then(|i| i.as_i64()))
                            .map(|port| (port, exit))
                    })
            };
            let Some((port, exit)) = found else { continue };
            tx.execute(
                "UPDATE automation_run_value SET port_id = ?1, exit_id = COALESCE(exit_id, ?2) WHERE id = ?3",
                rusqlite::params![port, exit, id],
            )?;
        }
        tx.execute_batch("ALTER TABLE automation_run_value DROP COLUMN name;")?;
    }
    Ok(())
}

/// v59: the shared documents go, and `automation_action.note` arrives (`AMB-D-952`).
///
/// **Why the rows are not carried anywhere.** A document was a place to write material a prompt would
/// otherwise repeat, handed to a placement and read into every step opened under it. There are two ways
/// into a prompt from here on — the preamble and the step's own prompt — and neither takes a row: the
/// preamble is Amenbo's own text, and a step's prompt is the one a person wrote in it. So there is no
/// column these bodies belong in, and copying them into one would put the same words in two places
/// where the point of the change is that they are in one.
///
/// The order is the `RESTRICT` clause's: a link names the document, so the link table goes before the
/// document table does — dropping a table something still points rows at is refused. The third name of
/// that family, `automation_step_note`, went at v56 (the_note_table_v50_lays_down_is_dropped).
///
/// **`DROP` alone, with no `DELETE` in front of it.** A `DROP` takes the rows with it and is prepared
/// against no parent, which is what keeps this two statements rather than four.
///
/// **The word index is swept by hand.** A document's `body` was the one face on the automation side
/// (`search::FACES`), and its copies in `search_doc` are not reached by dropping the table they were
/// taken from — nothing joins them back. `search_fts` follows on its own: the triggers on `search_doc`
/// carry every delete into it.
///
/// **The column is appended only where it is missing**, v53's guard and for its reason: a store born
/// from today's registry already carries it, stamped back to a version below this one.
fn take_the_shared_documents_away(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    tx.execute_batch(
        "DROP TABLE IF EXISTS automation_placement_note;
         DROP TABLE IF EXISTS automation_note;",
    )?;
    tx.execute("DELETE FROM search_doc WHERE owner_kind = 'automation_note'", [])?;

    let carries_note: i64 = tx.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('automation_action') WHERE name = 'note'",
        [],
        |r| r.get(0),
    )?;
    if carries_note == 0 {
        tx.execute_batch("ALTER TABLE automation_action ADD COLUMN note TEXT NOT NULL DEFAULT '';")?;
    }
    Ok(())
}

/// v61: `automation_run.acknowledged_at` — when a person said they had seen a failed run
/// (`AMB-D-955`).
///
/// **A plain `ALTER TABLE … ADD COLUMN`.** The column is nullable, so every row already there reads as
/// not acknowledged — which is true of every failure in a store that had no way to say it. The `CHECK`
/// is the one every timestamp column carries, frozen here as text. A store born from a registry that
/// already has the column, stamped back to an earlier version, is left as it is.
fn let_a_failure_be_acknowledged(ctx: &Ctx<'_>) -> Result<()> {
    let has_column: i64 = ctx.tx.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('automation_run') WHERE name = 'acknowledged_at'",
        [],
        |r| r.get(0),
    )?;
    if has_column == 0 {
        ctx.tx.execute_batch(
            "ALTER TABLE automation_run ADD COLUMN acknowledged_at TEXT \
             CHECK(acknowledged_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z');",
        )?;
    }
    Ok(())
}

/// v64: a step's agent and model move off the step, onto the placement of its action
/// (`automation_placement_step`, `AMB-D-960`).
///
/// **What each step said is written onto every placement of its action**, one row per pair. An action
/// placed twice is asked for by the same agent at both spots until somebody chooses otherwise, which is
/// what it did before this step — so no run launched after the move is carried out by anyone else. A
/// step with the empty sentinel for an agent said nothing, and is left with nobody chosen.
///
/// **The table is laid down here in frozen text** as well as by genesis, for the reason v53's are: the
/// registry may reshape it tomorrow, and what this step built must keep meaning what it meant. A pair
/// already there is left alone, so a store stamped back and run forward again lands on what it had.
///
/// **The two columns go after the copy**, and only where they are still there: a store born from a
/// registry that no longer has them, stamped back to an earlier version, has nothing to copy or drop.
fn choose_the_agent_where_the_action_is_placed(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    tx.execute_batch(PLACEMENT_STEP_TABLE)?;
    let carries: i64 = tx.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('automation_action_step') WHERE name = 'agent'",
        [],
        |r| r.get(0),
    )?;
    if carries == 0 {
        return Ok(());
    }
    let now = crate::time::Timestamp::now().to_rfc3339_z();
    tx.execute(
        "INSERT INTO automation_placement_step (placement_id, step_id, agent, model, created_at, \
             updated_at) \
         SELECT p.id, s.id, s.agent, s.model, ?1, ?1 \
         FROM automation_placement p \
         JOIN automation_action_step s ON s.action_id = p.action_id \
         WHERE s.agent <> '' \
           AND NOT EXISTS (SELECT 1 FROM automation_placement_step c \
                           WHERE c.placement_id = p.id AND c.step_id = s.id) \
         ORDER BY p.id, s.id",
        rusqlite::params![now],
    )?;
    tx.execute_batch(
        "ALTER TABLE automation_action_step DROP COLUMN agent;
         ALTER TABLE automation_action_step DROP COLUMN model;",
    )?;
    Ok(())
}

/// The table v64 lays down — frozen text, like every step's.
const PLACEMENT_STEP_TABLE: &str = r"
CREATE TABLE IF NOT EXISTS automation_placement_step (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    placement_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_placement(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    step_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_action_step(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    agent TEXT NOT NULL DEFAULT '',
    model TEXT,
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    UNIQUE (placement_id, step_id)
);
";

/// v60: `automation_run.status` ends on `completed`, `failed` or `canceled` in place of `done` and
/// `stopped` (`AMB-D-955`).
///
/// **What the rows become.** `done` is the picture run out, which is `completed`. A `stopped` run that a
/// person stopped (`by_human`) is `canceled`, and loses the reason — a cancel carries none. Every other
/// `stopped` run is `failed` and keeps the reason it has. The reason set takes `no_input` and `halted` — what
/// an input nothing filled and a way out that calls a person write — and drops `by_human`.
///
/// **A `stopped` row with no reason stays without one.** It is a run that halted on a way out, ran out
/// of picture mid-walk, or had an input nothing filled, and the row does not say which. It becomes
/// `failed`, because each of the three is; naming one of them would make the record say something it
/// never knew.
///
/// **The declarations first, the rows second, one transaction** — v51's order. SQLite checks a `CHECK`
/// on write and never on the rows already there, so the rows can be moved onto the new values once the
/// columns admit them. This is v9's procedure met an eighth time, copied rather than called, for the
/// reasons [`admit_rejected_task_status`] gives.
fn say_how_a_run_ended(ctx: &Ctx<'_>) -> Result<()> {
    /// The two closed sets as every store from v52 on declares them — frozen text, like every step's.
    const OLD_STATUS: &str = "CHECK(status IN ('', 'running', 'paused', 'done', 'stopped'))";
    const OLD_REASON: &str =
        "CHECK(stopped_reason IN ('crashed', 'max_times', 'no_agent', 'by_human', 'no_way_on'))";
    /// The same columns with the three endings, and the reasons only a failure carries.
    const NEW_STATUS: &str =
        "CHECK(status IN ('', 'running', 'paused', 'completed', 'failed', 'canceled'))";
    const NEW_REASON: &str = "CHECK(stopped_reason IN ('crashed', 'max_times', 'no_agent', 'no_input', \
                              'no_way_on', 'halted'))";

    let declared: String = ctx.tx.query_row(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'automation_run'",
        [],
        |r| r.get(0),
    )?;
    // Already rewritten is read off the values, not this step's spelling of the reason set: the
    // registry's set has moved on since (v69 widens it), and a store born from it carries the wider one.
    if !(declared.contains(NEW_STATUS) && declared.contains("'halted'")) {
        // Not already rewritten: a store born from a registry that carries the new sets, stamped back
        // to an earlier version, is the one that arrives here with nothing to rewrite.
        for expected in [OLD_STATUS, OLD_REASON] {
            if !declared.contains(expected) {
                return Err(super::StoreEngineError::UnrecognisedDdl {
                    table: "automation_run",
                    expected,
                });
            }
        }
        let rewritten = declared.replace(OLD_STATUS, NEW_STATUS).replace(OLD_REASON, NEW_REASON);

        let before = column_names(ctx.tx, "automation_run")?;
        ctx.tx.execute_batch("PRAGMA writable_schema = ON;")?;
        let wrote = ctx.tx.execute(
            "UPDATE sqlite_master SET sql = ?1 WHERE type = 'table' AND name = 'automation_run'",
            [&rewritten],
        );
        // `RESET` both shuts the door and drops the connection's parsed schema, so the `UPDATE`s below
        // see the new sets instead of the ones this connection read at open.
        ctx.tx.execute_batch("PRAGMA writable_schema = RESET;")?;
        wrote?;
        let after = column_names(ctx.tx, "automation_run")?;
        if before != after {
            return Err(super::StoreEngineError::UnrecognisedDdl {
                table: "automation_run",
                expected: OLD_STATUS,
            });
        }
    }

    ctx.tx.execute_batch(
        "UPDATE automation_run SET status = 'completed' WHERE status = 'done';
         UPDATE automation_run SET status = 'canceled', stopped_reason = NULL
          WHERE status = 'stopped' AND stopped_reason = 'by_human';
         UPDATE automation_run SET status = 'failed' WHERE status = 'stopped';",
    )?;
    Ok(())
}

/// v52: `automation_run.stopped_reason` admits `no_way_on`.
///
/// The value reached the model with the watch that writes it
/// ([`crate::model::AutomationStoppedReason::NoWayOn`], `AMB-T-5296`) and never reached the column, so
/// every store refused the write: a run the watch found nowhere to open for stayed `running`, holding
/// the task it had taken, and the watch said so in the log once a second. The set is widened rather
/// than the write being softened, because the reason is what tells that ending apart from the three
/// the reader could have caused.
///
/// **This is v9's procedure met a seventh time, copied rather than called** — the reasons
/// [`admit_rejected_task_status`] gives at length. Nothing is written to the rows: no row can be
/// carrying a value the column never accepted.
fn admit_the_run_with_nowhere_to_go(ctx: &Ctx<'_>) -> Result<()> {
    /// The closed set as every store from v50 on declares it — frozen text, like every step's.
    const NARROW: &str =
        "CHECK(stopped_reason IN ('crashed', 'max_times', 'no_agent', 'by_human'))";
    /// The same set with the ending the watch writes.
    const WIDE: &str =
        "CHECK(stopped_reason IN ('crashed', 'max_times', 'no_agent', 'by_human', 'no_way_on'))";

    let declared: String = ctx.tx.query_row(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'automation_run'",
        [],
        |r| r.get(0),
    )?;
    if declared.contains(WIDE) || (!declared.contains(NARROW) && declared.contains("'no_way_on'")) {
        // Already wide: a store born from a registry that carries the value, stamped back to an
        // earlier version. Nothing to widen, and nothing wrong. The registry's set may have moved on
        // since (v60 renames it), so what is read is the value, not this step's own spelling of the set.
        return Ok(());
    }
    if !declared.contains(NARROW) {
        return Err(super::StoreEngineError::UnrecognisedDdl {
            table: "automation_run",
            expected: NARROW,
        });
    }
    let widened = declared.replace(NARROW, WIDE);

    let before = column_names(ctx.tx, "automation_run")?;
    ctx.tx.execute_batch("PRAGMA writable_schema = ON;")?;
    let wrote = ctx.tx.execute(
        "UPDATE sqlite_master SET sql = ?1 WHERE type = 'table' AND name = 'automation_run'",
        [&widened],
    );
    // `RESET` both shuts the door and drops the connection's parsed schema, so the very next
    // statement sees the widened `CHECK` instead of the one this connection read at open.
    ctx.tx.execute_batch("PRAGMA writable_schema = RESET;")?;
    wrote?;
    let after = column_names(ctx.tx, "automation_run")?;
    if before != after {
        return Err(super::StoreEngineError::UnrecognisedDdl {
            table: "automation_run",
            expected: NARROW,
        });
    }
    Ok(())
}

/// v51: `automation_run.status` loses `queued` (`AMB-D-947`).
///
/// **Why the value cannot simply be left declared and unused.** A row still reading `queued` is one no
/// build from here on can hydrate — the value has no variant to parse into — and nothing would ever
/// clear it: what promoted a queued run was a lane being handed back, and there are no lanes any more.
/// It would sit there holding its automation undeletable (`RESTRICT`) for as long as the store lives.
///
/// **Where those rows land: `stopped`, reason `crashed`.** That is the answer the startup sweep already
/// gave them ([`crate::ops::automation_stop::sweep`]), and it is the true one — the run was waiting for
/// a terminal in a window that is gone, and no window since has been able to give it one. `ended_at` is
/// stamped with the moment of the migration, because a run with no end is one a face reads as still
/// going.
///
/// **The declaration first, the rows second, one transaction** — v48's order, and for its reason.
/// SQLite checks a `CHECK` on write and never on the rows already there, so narrowing the set while
/// `queued` is still written in the column is safe, and `stopped` is in both sets either way.
///
/// **This is v9's procedure met a sixth time, copied rather than called.** SQLite has no
/// `ALTER TABLE … DROP CONSTRAINT`, and the rebuild-and-swap its documentation prescribes is closed for
/// the reason [`admit_rejected_task_status`] gives at length — enforcement is on and four tables
/// reference `automation_run`. A step is frozen at the meaning it had when it was written, so it names
/// its own clause in its own text.
fn take_the_run_queue_away(ctx: &Ctx<'_>) -> Result<()> {
    /// The closed set as every store from v50 on declares it — frozen text, like every step's.
    const WITH_QUEUE: &str =
        "CHECK(status IN ('', 'queued', 'running', 'paused', 'done', 'stopped'))";
    /// The same column with the four states a run can still be in.
    const WITHOUT_QUEUE: &str = "CHECK(status IN ('', 'running', 'paused', 'done', 'stopped'))";

    let declared: String = ctx.tx.query_row(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'automation_run'",
        [],
        |r| r.get(0),
    )?;
    // Already narrowed: a store born from a registry that no longer carries the value, stamped back to
    // an earlier version, is the one that arrives here with nothing to rewrite. The registry's set may
    // have moved on since (v60 renames the endings), so what is read is the value's absence, not this
    // step's own spelling of the set.
    let narrowed_already =
        declared.contains(WITHOUT_QUEUE) || !declared.contains("'queued'");
    if !narrowed_already {
        if !declared.contains(WITH_QUEUE) {
            return Err(super::StoreEngineError::UnrecognisedDdl {
                table: "automation_run",
                expected: WITH_QUEUE,
            });
        }
        let narrowed = declared.replace(WITH_QUEUE, WITHOUT_QUEUE);

        let before = column_names(ctx.tx, "automation_run")?;
        ctx.tx.execute_batch("PRAGMA writable_schema = ON;")?;
        let wrote = ctx.tx.execute(
            "UPDATE sqlite_master SET sql = ?1 WHERE type = 'table' AND name = 'automation_run'",
            [&narrowed],
        );
        // `RESET` both shuts the door and drops the connection's parsed schema, so the `UPDATE` below
        // sees the new set instead of the one this connection read at open.
        ctx.tx.execute_batch("PRAGMA writable_schema = RESET;")?;
        wrote?;
        let after = column_names(ctx.tx, "automation_run")?;
        if before != after {
            return Err(super::StoreEngineError::UnrecognisedDdl {
                table: "automation_run",
                expected: WITH_QUEUE,
            });
        }
    }

    ctx.tx.execute_batch(
        "UPDATE automation_run
            SET status = 'stopped',
                stopped_reason = 'crashed',
                ended_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now'),
                updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
          WHERE status = 'queued';",
    )?;
    Ok(())
}

/// v50: the floor the automation feature stands on — fifteen tables, and three widenings of what the
/// store already had.
///
/// **The tables are `CREATE TABLE IF NOT EXISTS` over frozen text.** Genesis runs the registry's DDL
/// before this chain on every open, so a store arriving here has already been given every one of them
/// and there is nothing left for these statements to do; what they are for is the store that is *not*
/// opened by this build first — and, more to the point, the version. The text is the step's own and
/// does not follow the registry: renaming a column tomorrow must not reach back into a store migrated
/// today.
///
/// **Three things the tables alone would not give an existing store.**
///
/// 1. `task_comment.automation_run_step_id` — an `ALTER TABLE ADD COLUMN`, which is the one shape that
///    reaches a table `IF NOT EXISTS` has already left alone. It is nullable with no default, which is
///    also what SQLite requires of a column added with a `REFERENCES` clause.
/// 2. `attachment.target_type` admits one more kind. A `CHECK` cannot be altered, and the
///    rebuild-and-swap SQLite documents is closed here for the reason
///    [`admit_rejected_task_status`] gives at length — so the declaration is rewritten in place, the
///    fifth time that procedure is met and the fifth time it is written out rather than shared: a
///    step is frozen at the meaning it had when it was written, and a helper would move under it.
/// 3. The index on `automation_run_task(task_id)`, which is `IF NOT EXISTS` for the same reason the
///    tables are.
fn lay_the_automation_tables_down(ctx: &Ctx<'_>) -> Result<()> {
    /// The `target_type` set as every store from the baseline on declares it — frozen text.
    const NARROW: &str =
        "CHECK(target_type IN ('', 'task', 'decision', 'task_comment', 'decision_comment'))";
    /// The same set with the step execution a produced file hangs off.
    const WIDE: &str = "CHECK(target_type IN ('', 'task', 'decision', 'task_comment', \
         'decision_comment', 'automation_run_step'))";

    ctx.tx.execute_batch(TABLES)?;

    // The column is added only where it is missing: a store born from today's registry already has it,
    // and `ADD COLUMN` has no `IF NOT EXISTS`.
    if !column_names(ctx.tx, "task_comment")?.iter().any(|c| c == "automation_run_step_id") {
        ctx.tx.execute_batch(
            "ALTER TABLE task_comment ADD COLUMN automation_run_step_id BIGINT \
                 REFERENCES automation_run_step(id) \
                 ON DELETE SET NULL ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED;",
        )?;
    }

    let declared: String = ctx.tx.query_row(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'attachment'",
        [],
        |r| r.get(0),
    )?;
    if !declared.contains(WIDE) {
        // Not already wide: a store born from a registry that carries the kind, stamped back to an
        // earlier version, is the one that arrives here with nothing to rewrite.
        if !declared.contains(NARROW) {
            return Err(super::StoreEngineError::UnrecognisedDdl {
                table: "attachment",
                expected: NARROW,
            });
        }
        let widened = declared.replace(NARROW, WIDE);

        let before = column_names(ctx.tx, "attachment")?;
        ctx.tx.execute_batch("PRAGMA writable_schema = ON;")?;
        let wrote = ctx.tx.execute(
            "UPDATE sqlite_master SET sql = ?1 WHERE type = 'table' AND name = 'attachment'",
            [&widened],
        );
        // `RESET` both shuts the door and drops the connection's parsed schema, so the next statement
        // sees the widened `CHECK` instead of the one this connection read at open.
        ctx.tx.execute_batch("PRAGMA writable_schema = RESET;")?;
        wrote?;
        let after = column_names(ctx.tx, "attachment")?;
        if before != after {
            return Err(super::StoreEngineError::UnrecognisedDdl {
                table: "attachment",
                expected: NARROW,
            });
        }
    }

    ctx.tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS automation_run_task_by_task ON automation_run_task(task_id);",
    )?;
    Ok(())
}

/// The fifteen tables as this step lays them down — the shape the registry emitted when it was
/// written, spelled out here so that what a store already migrated holds cannot be moved by a later
/// edit to the registry.
const TABLES: &str = r"
CREATE TABLE IF NOT EXISTS automation_action (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    project_id BIGINT REFERENCES project(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    name TEXT NOT NULL DEFAULT '',
    prompt TEXT NOT NULL DEFAULT '',
    order_key TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
CREATE TABLE IF NOT EXISTS automation (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    project_id BIGINT NOT NULL DEFAULT 0 REFERENCES project(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    name TEXT NOT NULL DEFAULT '',
    notes TEXT NOT NULL DEFAULT '',
    preamble TEXT NOT NULL DEFAULT '',
    entry_step_id BIGINT REFERENCES automation_step(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    archived BOOLEAN NOT NULL DEFAULT 0 CHECK(archived IN (0, 1)),
    order_key TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
CREATE TABLE IF NOT EXISTS automation_note (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    automation_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    name TEXT NOT NULL DEFAULT '',
    body TEXT NOT NULL DEFAULT '',
    order_key TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
CREATE TABLE IF NOT EXISTS automation_step (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    automation_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    name TEXT NOT NULL DEFAULT '',
    action_id BIGINT REFERENCES automation_action(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    prompt TEXT,
    agent TEXT NOT NULL DEFAULT '',
    model TEXT,
    interactive BOOLEAN NOT NULL DEFAULT 0 CHECK(interactive IN (0, 1)),
    work_dir_ref TEXT,
    report_to_task BOOLEAN NOT NULL DEFAULT 0 CHECK(report_to_task IN (0, 1)),
    show_history BOOLEAN NOT NULL DEFAULT 0 CHECK(show_history IN (0, 1)),
    order_key TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
CREATE TABLE IF NOT EXISTS automation_cfg (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    owner_kind TEXT NOT NULL DEFAULT '' CHECK(owner_kind IN ('', 'step', 'action')),
    owner_id BIGINT NOT NULL DEFAULT 0,
    name TEXT NOT NULL DEFAULT '',
    kind TEXT NOT NULL DEFAULT '' CHECK(kind IN ('', 'taskfilter', 'folder', 'choice', 'number', 'text')),
    required BOOLEAN NOT NULL DEFAULT 0 CHECK(required IN (0, 1)),
    options TEXT,
    value TEXT,
    order_key TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
CREATE TABLE IF NOT EXISTS automation_step_note (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    step_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_step(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    note_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_note(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    order_key TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
CREATE TABLE IF NOT EXISTS automation_exit (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    owner_kind TEXT NOT NULL DEFAULT '' CHECK(owner_kind IN ('', 'step', 'action')),
    owner_id BIGINT NOT NULL DEFAULT 0,
    name TEXT,
    order_key TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
CREATE TABLE IF NOT EXISTS automation_port (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    owner_kind TEXT NOT NULL DEFAULT '' CHECK(owner_kind IN ('', 'step', 'action', 'exit')),
    owner_id BIGINT NOT NULL DEFAULT 0,
    direction TEXT NOT NULL DEFAULT '' CHECK(direction IN ('', 'in', 'out')),
    name TEXT NOT NULL DEFAULT '',
    kind TEXT NOT NULL DEFAULT '' CHECK(kind IN ('', 'value', 'file', 'task_take', 'task_make')),
    required BOOLEAN NOT NULL DEFAULT 0 CHECK(required IN (0, 1)),
    order_key TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
CREATE TABLE IF NOT EXISTS automation_edge (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    automation_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    from_step_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_step(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    exit_name TEXT,
    to_step_id BIGINT REFERENCES automation_step(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    ends TEXT NOT NULL DEFAULT '' CHECK(ends IN ('', 'go', 'done', 'halt')),
    max_times BIGINT,
    order_key TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
CREATE TABLE IF NOT EXISTS automation_wire (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    automation_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    from_step_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_step(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    from_exit_name TEXT,
    from_port_name TEXT NOT NULL DEFAULT '',
    to_step_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_step(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    to_port_name TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
CREATE TABLE IF NOT EXISTS automation_run (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    automation_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    project_id BIGINT NOT NULL DEFAULT 0 REFERENCES project(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    status TEXT NOT NULL DEFAULT '' CHECK(status IN ('', 'queued', 'running', 'paused', 'done', 'stopped')),
    pause_requested BOOLEAN NOT NULL DEFAULT 0 CHECK(pause_requested IN (0, 1)),
    stopped_reason TEXT CHECK(stopped_reason IN ('crashed', 'max_times', 'no_agent', 'by_human')),
    started_by_kind TEXT CHECK(started_by_kind IN ('human', 'ai')),
    started_at TEXT CHECK(started_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    ended_at TEXT CHECK(ended_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
CREATE TABLE IF NOT EXISTS automation_run_def (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    run_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_run(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    step_id BIGINT REFERENCES automation_step(id) ON DELETE SET NULL ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    name TEXT NOT NULL DEFAULT '',
    prompt TEXT,
    agent TEXT NOT NULL DEFAULT '',
    model TEXT,
    interactive BOOLEAN NOT NULL DEFAULT 0 CHECK(interactive IN (0, 1)),
    work_dir_ref TEXT,
    report_to_task BOOLEAN NOT NULL DEFAULT 0 CHECK(report_to_task IN (0, 1)),
    show_history BOOLEAN NOT NULL DEFAULT 0 CHECK(show_history IN (0, 1)),
    exits TEXT NOT NULL DEFAULT '',
    ins TEXT NOT NULL DEFAULT '',
    cfg TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
CREATE TABLE IF NOT EXISTS automation_run_task (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    run_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_run(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    seq BIGINT NOT NULL DEFAULT 0,
    task_id BIGINT REFERENCES task(id) ON DELETE SET NULL ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    started_at TEXT CHECK(started_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    ended_at TEXT CHECK(ended_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
CREATE TABLE IF NOT EXISTS automation_run_step (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    run_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_run(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    run_def_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_run_def(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    run_task_id BIGINT REFERENCES automation_run_task(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    seq BIGINT NOT NULL DEFAULT 0,
    exit_name TEXT,
    report TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT '' CHECK(status IN ('', 'running', 'done', 'failed', 'stopped')),
    started_at TEXT CHECK(started_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    ended_at TEXT CHECK(ended_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
CREATE TABLE IF NOT EXISTS automation_run_value (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    run_step_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_run_step(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    direction TEXT NOT NULL DEFAULT '' CHECK(direction IN ('', 'in', 'out')),
    exit_name TEXT,
    name TEXT NOT NULL DEFAULT '',
    kind TEXT NOT NULL DEFAULT '' CHECK(kind IN ('', 'value', 'file', 'task_take', 'task_make')),
    value TEXT,
    attachment_id BIGINT REFERENCES attachment(id) ON DELETE SET NULL ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    task_id BIGINT REFERENCES task(id) ON DELETE SET NULL ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    from_run_step_id BIGINT REFERENCES automation_run_step(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
";

/// v43: take the plugin mechanism's tables and its execution log away (`AMB-D-884`).
///
/// The tables first, on the step's own transaction. The log is `<base>/plugin-runs.jsonl` and its lock
/// sidecar — a file, so it cannot ride that transaction, and it goes last for the reason v42's directories
/// do: an interruption leaves a log nothing reads rather than a table nothing can be read out of. Neither
/// is missed if it is already gone, which is every store born after this step.
fn drop_the_plugin_mechanism(ctx: &Ctx<'_>) -> Result<()> {
    ctx.tx.execute_batch(
        "DROP TABLE IF EXISTS plugin_queue;
         DROP TABLE IF EXISTS plugin_runner;
         DROP TABLE IF EXISTS plugin_enable;
         DROP TABLE IF EXISTS plugin_secret;
         DROP TABLE IF EXISTS plugin_config;",
    )?;
    for name in ["plugin-runs.jsonl", "plugin-runs.jsonl.lock"] {
        let _ = std::fs::remove_file(ctx.base_dir.join(name));
    }
    Ok(())
}

/// v44: spell the outbox and its cursors for what reads them (`AMB-D-901`, `AMB-T-4770`).
///
/// **The genesis table is dropped before the rename, and that is the whole reason this is not one
/// `ALTER TABLE`.** Genesis is `CREATE TABLE IF NOT EXISTS` over today's registry and runs before this
/// chain on every open, so a store arriving here already carries an `outbox` — created empty moments ago,
/// since nothing writes between genesis and the chain — and `ALTER TABLE … RENAME TO outbox` would fail
/// on a name already taken. Dropping it first is what leaves the rename a rename: the rows, the
/// `AUTOINCREMENT` high-water mark in `sqlite_sequence` and the reader's cursor all stay the numbers they
/// were, which is what keeps a drive mid-walk from reading its own store as a gap.
///
/// A store below v4 predates the outbox entirely and has nothing under the old name — genesis gave it
/// today's `outbox` and there is nothing to carry, so the rename is skipped and the keys, which such a
/// store never wrote either, simply match nothing.
fn rename_the_outbox(ctx: &Ctx<'_>) -> Result<()> {
    if table_is_here(ctx.tx, "plugin_outbox")? {
        ctx.tx.execute_batch(
            "DROP TABLE IF EXISTS outbox;
             ALTER TABLE plugin_outbox RENAME TO outbox;",
        )?;
    }
    // Frozen text, like every step's: the three keys the store had then. A plain `UPDATE` and not an
    // upsert — the new spellings are written by builds from this version on, and those have already run
    // this step, so there is nothing here for them to collide with.
    ctx.tx.execute_batch(
        "UPDATE store_meta SET key = 'outbox_cursor'
             WHERE key = 'plugin_dispatch_cursor';
         UPDATE store_meta SET key = 'outbox_cursor_face'
             WHERE key = 'plugin_dispatch_cursor_face';
         UPDATE store_meta SET key = 'outbox_truncated_through'
             WHERE key = 'plugin_outbox_truncated_through';",
    )?;
    Ok(())
}

/// v45: the panes' ids stop being counted and start being drawn (`AMB-D-897`, `AMB-T-4843`).
///
/// Every id in the kept arrangement is replaced with a version 4 UUID, once. What the old numbers
/// cost is in the step's note above; what they cannot do afterwards is collide, whatever becomes of
/// the row they were kept beside.
///
/// **The two per-pane homes move with them.** Codex and Gemini come back by the directory they run
/// in, and that directory is named by the pane's id (`app/src-tauri/src/pane_home.rs`) — an id
/// rewritten on its own would leave each of those panes opening an empty conversation, with the one
/// the reader was in left under a name nothing claims. The two names are spelled here in frozen
/// text, as every step's are: what they are called tomorrow is that file's to say, and what they
/// were called when this ran is this step's to remember.
///
/// **The handle on those two rows moves with the directory.** What they come back by *is* that
/// path, so a row left naming the old one would send the pane to a directory that is no longer
/// there. The other four come back by a session id, which carries nothing of the pane's id and is
/// left alone — which is what the separator before the old name is asked about.
///
/// **What will not move is let go rather than raised.** A home that cannot be renamed costs one
/// pane its way back; a step that failed over it would cost the reader the whole arrangement. The
/// row is rewritten either way, so the ids and the directories cannot end up half converted in
/// opposite directions.
fn draw_the_pane_ids_afresh(ctx: &Ctx<'_>) -> Result<()> {
    // The key the talk window's arrangement is kept under, and the two directories its panes' homes
    // sit in — all three as they were spelled when this step was written.
    const LAYOUT: &str = "talk.layout";
    const HOMES: &[&str] = &["codex-homes", "gemini-homes"];

    let kept: Option<String> = ctx
        .tx
        .query_row("SELECT value FROM store_meta WHERE key = ?1", [LAYOUT], |row| row.get(0))
        .optional()?;
    // A store that never laid a window out, and one whose row will not parse, both have nothing to
    // convert: the window reads such a row as no arrangement at all and lays itself out afresh.
    let Some(Ok(mut row)) = kept.map(|json| serde_json::from_str::<serde_json::Value>(&json)) else {
        return Ok(());
    };
    let Some(panes) = row.get_mut("panes").and_then(|panes| panes.as_array_mut()) else {
        return Ok(());
    };
    for pane in panes {
        let Some(was) = pane.get("id").and_then(|id| id.as_str()).map(str::to_owned) else {
            continue;
        };
        let now = crate::harness::uuid_v4();
        for homes in HOMES {
            let root = ctx.base_dir.join(homes);
            if root.join(&was).is_dir() {
                let _ = std::fs::rename(root.join(&was), root.join(&now));
            }
        }
        if let Some(head) = pane
            .get("resume")
            .and_then(|resume| resume.as_str())
            .and_then(|resume| resume.strip_suffix(&was))
            .filter(|head| head.ends_with('/') || head.ends_with('\\'))
            .map(str::to_owned)
        {
            pane["resume"] = serde_json::Value::String(format!("{head}{now}"));
        }
        pane["id"] = serde_json::Value::String(now);
    }
    ctx.tx.execute(
        "UPDATE store_meta SET value = ?2 WHERE key = ?1",
        rusqlite::params![LAYOUT, row.to_string()],
    )?;
    Ok(())
}

/// v49: give every pane the size that the split its project was held at comes to (`AMB-D-939`).
///
/// **One answer for a project becomes one answer per pane.** The split said how many panes a page of
/// that project drew; the size says how much of a page one pane takes, and the two say the same thing
/// wherever a project's panes were all the same — which they were, there being no way to say anything
/// else. So every pane of a project takes its project's split, and a project nobody answered for
/// leaves its panes at the whole page.
///
/// **The one split an older build wrote is folded in on the way**, under the project the face was on
/// — the same fold `crate::frames` did on every read until this step took it over. A row naming no
/// project has nowhere to put it, and lets it go: a count with nothing to hold it against is not an
/// answer about anything.
///
/// A count this build has no size for is let go the same way. It was written by a build that offered
/// some other split, and a pane put back at a guess would be this step inventing what the reader left.
///
/// The three keys go with the write, so the row that comes out has one shape in it and not two.
fn lay_the_panes_out_by_size(ctx: &Ctx<'_>) -> Result<()> {
    // The key the talk window's arrangement is kept under, and the fields as they were spelled when
    // this step was written.
    const LAYOUT: &str = "talk.layout";

    /// The size a split comes to, or `None` for a count this build cannot draw.
    fn size_of(count: u64, orient: Option<&str>) -> Option<&'static str> {
        Some(match count {
            1 => "whole",
            2 if orient == Some("down") => "half-down",
            2 => "half",
            4 => "quarter",
            6 => "sixth",
            8 => "eighth",
            _ => return None,
        })
    }

    let kept: Option<String> = ctx
        .tx
        .query_row("SELECT value FROM store_meta WHERE key = ?1", [LAYOUT], |row| row.get(0))
        .optional()?;
    // A store that never laid a window out, and one whose row will not parse, both have nothing to
    // convert: the window reads such a row as no arrangement at all and lays itself out afresh.
    let Some(Ok(mut row)) = kept.map(|json| serde_json::from_str::<serde_json::Value>(&json)) else {
        return Ok(());
    };
    // The answers by project, as this row has them — the set, or the one split an older build wrote
    // put back under the project it was set on.
    let mut splits: std::collections::BTreeMap<String, &'static str> = row
        .get("splits")
        .and_then(|splits| splits.as_object())
        .map(|splits| {
            splits
                .iter()
                .filter_map(|(project, split)| {
                    let count = split.get("count")?.as_u64()?;
                    let orient = split.get("orient").and_then(|orient| orient.as_str());
                    Some((project.clone(), size_of(count, orient)?))
                })
                .collect()
        })
        .unwrap_or_default();
    if splits.is_empty() {
        if let (Some(count), Some(project)) = (
            row.get("count").and_then(serde_json::Value::as_u64),
            row.get("project").and_then(serde_json::Value::as_u64),
        ) {
            let orient = row.get("orient").and_then(|orient| orient.as_str());
            if let Some(size) = size_of(count, orient) {
                splits.insert(project.to_string(), size);
            }
        }
    }
    if let Some(panes) = row.get_mut("panes").and_then(|panes| panes.as_array_mut()) {
        for pane in panes {
            let size = pane
                .get("project")
                .and_then(serde_json::Value::as_u64)
                .and_then(|project| splits.get(&project.to_string()))
                .copied()
                .unwrap_or("whole");
            pane["size"] = serde_json::Value::String(size.to_owned());
        }
    }
    if let Some(row) = row.as_object_mut() {
        row.remove("splits");
        row.remove("count");
        row.remove("orient");
    }
    ctx.tx.execute(
        "UPDATE store_meta SET value = ?2 WHERE key = ?1",
        rusqlite::params![LAYOUT, row.to_string()],
    )?;
    Ok(())
}

/// The four plugins Amenbo published itself, whose work the body took over (`AMB-D-881`,
/// `AMB-D-884`). Frozen text, like every step's: whatever this build calls them later, these are the
/// names the rows on disk were written under.
const PLUGINS_TAKEN_IN: &[&str] = &["mail", "slack", "viewer", "worktree"];

/// What the mail and slack manifests both declared as the events a project reported when nobody had
/// ticked anything. A manifest is a file on the plugin's own disk, gone by the time anybody reads this
/// step again, so the list is written out here — a project whose `events` row is absent chose nothing,
/// and this is what "nothing" meant.
const EVENTS_REPORTED_BY_DEFAULT: &[&str] = &[
    "task.created",
    "task.status_changed",
    "task.done",
    "task.rejected",
    "task.due",
    "task.due_tomorrow",
];

/// The `store_meta` key the handover leaves its account under, for the surfaces to say once
/// (`crate::handover`).
const HANDOVER_KEY: &str = "plugins_carried_in";

/// One plugin setting or secret, addressed the way both tables address it.
type PluginRows = std::collections::BTreeMap<(Option<i64>, String, String), String>;

/// v42: **carry what the four official plugins held into the body, then take them away**
/// (`AMB-D-884`).
///
/// `plugin_uninstall` is deliberately not the road (`AMB-D-357`): it always purges the secrets, and the
/// Viewer's `encryption_key` going with them would leave every paired phone reading nothing, with no way
/// back but standing a new server up and photographing a new code on each one. So the taking-in happens
/// first, by hand, and only what has been taken in is removed.
///
/// Where each one lands:
///
/// | plugin | carried to |
/// |---|---|
/// | slack | a `notify_target` on the device's shelf, its webhook in `secret`; the project's own rows say what it reports (`AMB-D-885`) |
/// | mail | the same, the relay on the row and the password in `secret`; `to` becomes the project's `mail_to` |
/// | viewer | the three keys into `secret` under the device's own address (`AMB-D-886`); the switch only where it was off |
/// | worktree | nothing — it never had a setting (`AMB-D-881`) |
///
/// **One target per connection, not one per project.** Three projects pointing at the same webhook were
/// three copies of it; the shelf holds it once and all three select it, which is the whole of why the
/// shelf exists. A migrated target is named after its kind and numbered — there is nothing in a webhook
/// a screen may show, and a name is one edit to change.
///
/// **What a project reported replaces what its row says, rather than joining it.** A project created by
/// a build that already had notifications carries the six events every project starts with, which nobody
/// chose for it; the plugin's set is the one somebody actually ticked. The targets are added rather than
/// replaced — a selection is not restored by dropping one.
///
/// **The carrier's memory is not carried.** `sync-state.json` goes with the plugin's directory, cursor
/// and queue together. Keeping the cursor alone would say the ledger had been read past rows that were
/// copied out and never sent, and those fall out of the ledger's window and are never readable again; a
/// carrier that starts from nothing places the store whole, which costs one large send and no accuracy.
///
/// **What it writes goes on the change feed with the step**, as every step's does ([`run`]), and asks
/// nothing more of the Viewer: the only carrier, whose memory this very step throws away, places the
/// store whole next and starts reading the feed after it.
///
/// **The execution log is left where it lies.** `plugin-runs.jsonl` is a bounded, machine-local record of
/// what ran and why it failed, and it is the last trace of these four ever having run here; `AMB-D-387`
/// purges a plugin's lines on `plugin_uninstall`, which this deliberately is not. The file goes with the
/// mechanism (v43 below), not with the handover.
///
/// **What is deliberately not rolled back.** The rows ride the step's transaction; removing the
/// plugins' directories cannot. They go last, so an interruption leaves a plugin whose settings are
/// already in the body — inert, since no build after this one runs it — rather than a setting that
/// exists nowhere.
fn carry_the_official_plugins_into_the_body(ctx: &Ctx<'_>) -> Result<()> {
    // Each table is asked for on its own (table_is_here): they arrived at different versions, and a
    // store born after v43 took them away has none of them at all.
    let config = read_plugin_rows(ctx.tx, "plugin_config")?;
    let secret = read_plugin_rows(ctx.tx, "plugin_secret")?;
    let enabled = read_plugin_enables(ctx.tx)?;

    let viewer = carry_the_viewer(ctx, &config, &secret, &enabled)?;
    let carried = carry_the_notifiers(ctx, &config, &secret, &enabled)?;

    // The rows first, then the bodies. Both are "what the plugin was", and neither is read by any build
    // that has run this step.
    let held: Vec<String> = PLUGINS_TAKEN_IN.iter().map(|p| format!("'{p}'")).collect();
    let held = held.join(", ");
    for table in ["plugin_config", "plugin_secret", "plugin_enable", "plugin_queue"] {
        if !table_is_here(ctx.tx, table)? {
            continue;
        }
        ctx.tx.execute_batch(&format!("DELETE FROM {table} WHERE plugin IN ({held});"))?;
    }

    let mut found: Vec<&str> = Vec::new();
    for plugin in PLUGINS_TAKEN_IN {
        let dir = ctx.base_dir.join("plugins").join(plugin);
        let installed = dir.is_dir();
        if installed {
            found.push(plugin);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    if found.is_empty() && carried.targets == 0 && !viewer {
        return Ok(());
    }
    let note = serde_json::json!({
        "plugins": found,
        "targets": carried.targets,
        "projects": carried.projects,
        "viewer": viewer,
        "told": Vec::<String>::new(),
    });
    ctx.tx.execute(
        "INSERT INTO store_meta (key, value) VALUES (?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        rusqlite::params![HANDOVER_KEY, note.to_string()],
    )?;
    Ok(())
}

/// Every row of one of the two plugin tables, keyed by the address both of them use.
fn read_plugin_rows(tx: &Transaction<'_>, table: &str) -> Result<PluginRows> {
    if !table_is_here(tx, table)? {
        return Ok(PluginRows::new());
    }
    let sql = format!("SELECT project_id, plugin, field_key, value FROM {table}");
    let mut stmt = tx.prepare(&sql)?;
    let rows = stmt.query_map([], |r| {
        Ok((
            (r.get::<_, Option<i64>>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?),
            r.get::<_, String>(3)?,
        ))
    })?;
    let mut out = PluginRows::new();
    for row in rows {
        let (address, value) = row?;
        out.insert(address, value);
    }
    Ok(out)
}

/// Which `(layer, plugin)` pairs have an enable row — `None` as the layer being the device's
/// (`AMB-D-601`).
fn read_plugin_enables(
    tx: &Transaction<'_>,
) -> Result<std::collections::BTreeSet<(Option<i64>, String)>> {
    if !table_is_here(tx, "plugin_enable")? {
        return Ok(std::collections::BTreeSet::new());
    }
    let mut stmt = tx.prepare("SELECT project_id, plugin FROM plugin_enable")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, String>(1)?)))?;
    rows.collect::<rusqlite::Result<_>>().map_err(Into::into)
}

/// One plugin's value for a field at a layer, `None` where the row is absent or empty — an empty
/// required-text column is what a half-written row carries, and it says no more than an absent one.
fn plugin_value(rows: &PluginRows, project: Option<i64>, plugin: &str, key: &str) -> Option<String> {
    rows.get(&(project, plugin.to_string(), key.to_string())).filter(|v| !v.is_empty()).cloned()
}

/// A device-layer value, falling back to whatever a project holds. The Viewer declared itself the
/// device's (`AMB-D-601`), but builds before that layer existed wrote its settings per project
/// (`AMB-D-434`) — and a key read from the wrong layer is better than a paired phone that goes dark.
fn device_or_any(rows: &PluginRows, plugin: &str, key: &str) -> Option<String> {
    if let Some(value) = plugin_value(rows, None, plugin, key) {
        return Some(value);
    }
    rows.iter()
        .find(|((_, p, k), v)| p == plugin && k == key && !v.is_empty())
        .map(|(_, v)| v.clone())
}

/// The Viewer's three keys into `secret`, and its switch where it was off. Answers whether anything of
/// the Viewer was there to carry.
///
/// **What is not in those two tables is not reported, and cannot be.** An absent row and an absent
/// table read alike here, and both read as a device that never had the plugin — which is the ordinary
/// case and the one this must stay quiet about. The shape it cannot tell from that is a store that
/// wrote these under a project and later deleted it: the rows went with the project, these two tables
/// keeping the cascade that Amenbo's own settings for a project keep (`RESTRICTED_TABLES`), long
/// before this step ever ran. The notifiers lose theirs the same way and are right to — a notifier is
/// the project's — and the Viewer is the device's, which is what makes the loss silent and wrong.
/// The chain itself carries them, from as far down as the layer key has been open
/// (`the_viewers_keys_ride_the_whole_chain_and_go_with_a_deleted_project`).
fn carry_the_viewer(
    ctx: &Ctx<'_>,
    config: &PluginRows,
    secret: &PluginRows,
    enabled: &std::collections::BTreeSet<(Option<i64>, String)>,
) -> Result<bool> {
    let mut carried = false;
    // The address the body keeps them at hangs off no row: one set of keys per device (`AMB-D-886`).
    for (rows, key) in
        [(config, "worker_url"), (secret, "auth_token"), (secret, "encryption_key")]
    {
        let Some(value) = device_or_any(rows, "viewer", key) else { continue };
        ctx.tx.execute(
            "INSERT OR IGNORE INTO secret \
                 (project_id, area, owner_id, field_key, value, created_at, updated_at) \
             VALUES (NULL, 'viewer', NULL, ?1, ?2, \
                 strftime('%Y-%m-%dT%H:%M:%SZ','now'), strftime('%Y-%m-%dT%H:%M:%SZ','now'))",
            rusqlite::params![key, value],
        )?;
        carried = true;
    }

    // **An absent switch reads as on**, which is right for a device that never had the plugin: standing
    // the server up is what turns the Viewer on, and nobody who never stood one up is carrying. The one
    // device this has to write for is the one that installed the plugin and turned it off — there, an
    // absent row would silently start carrying again.
    let installed = ctx.base_dir.join("plugins").join("viewer").is_dir();
    let switched_on = enabled.iter().any(|(_, plugin)| plugin == "viewer");
    if installed && !switched_on {
        ctx.tx.execute_batch("INSERT OR IGNORE INTO viewer_switch (id, sending) VALUES (1, 0);")?;
        carried = true;
    }
    Ok(carried || installed)
}

/// How much the notifiers' handover came to, for the account the surfaces read.
struct Carried {
    targets: usize,
    projects: usize,
}

/// Mail and slack into the device's shelf and each project's notification rows (`AMB-D-885`).
fn carry_the_notifiers(
    ctx: &Ctx<'_>,
    config: &PluginRows,
    secret: &PluginRows,
    enabled: &std::collections::BTreeSet<(Option<i64>, String)>,
) -> Result<Carried> {
    let projects: Vec<i64> = {
        let mut stmt = ctx.tx.prepare("SELECT id FROM project ORDER BY id")?;
        let rows = stmt.query_map([], |r| r.get::<_, i64>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };

    // One row per connection, however many projects pointed at it. The key is the connection itself, so
    // two projects holding the same webhook meet on the shelf rather than each raising a target.
    let mut shelf: std::collections::BTreeMap<(String, Vec<String>), i64> =
        std::collections::BTreeMap::new();
    let mut named: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    let mut touched = 0usize;

    for project in projects {
        let at = Some(project);
        let mut selected: Vec<i64> = Vec::new();
        let mut events: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        let mut mail_to: Option<String> = None;
        let mut on = false;

        for plugin in ["slack", "mail"] {
            let cfg = |key: &str| plugin_value(config, at, plugin, key);
            let connection: Vec<String> = match plugin {
                "slack" => match plugin_value(secret, at, plugin, "webhook_url") {
                    Some(url) => vec![url],
                    // A slack target *is* its webhook: with none there is no connection to shelve.
                    None => continue,
                },
                _ => {
                    let relay = [
                        cfg("smtp_host"),
                        cfg("smtp_port"),
                        cfg("smtp_user"),
                        cfg("from"),
                        plugin_value(secret, at, plugin, "smtp_password"),
                    ];
                    if relay.iter().all(Option::is_none) {
                        continue;
                    }
                    relay.into_iter().map(Option::unwrap_or_default).collect()
                }
            };
            on |= enabled.contains(&(at, plugin.to_string()));
            events.extend(match cfg("events") {
                Some(chosen) => chosen.split(',').map(str::trim).map(str::to_string).collect(),
                None => EVENTS_REPORTED_BY_DEFAULT.iter().map(|e| (*e).to_string()).collect::<Vec<_>>(),
            });
            if plugin == "mail" {
                mail_to = cfg("to");
            }
            let kind = if plugin == "slack" { "slack" } else { "mail" };
            let id = match shelf.get(&(kind.to_string(), connection.clone())) {
                Some(id) => *id,
                None => {
                    let nth = named.entry(kind).and_modify(|n| *n += 1).or_insert(1);
                    let id = raise_target(ctx, kind, *nth, &connection)?;
                    shelf.insert((kind.to_string(), connection), id);
                    id
                }
            };
            selected.push(id);
        }

        if selected.is_empty() {
            continue;
        }
        touched += 1;
        settle_project_notify(ctx, project, on, mail_to.as_deref())?;
        for target in selected {
            ctx.tx.execute(
                "INSERT OR IGNORE INTO project_notify_target \
                     (project_id, target_id, created_at, updated_at) \
                 VALUES (?1, ?2, strftime('%Y-%m-%dT%H:%M:%SZ','now'), \
                     strftime('%Y-%m-%dT%H:%M:%SZ','now'))",
                rusqlite::params![project, target],
            )?;
        }
        // Replaced, not joined: see this step's own docs.
        ctx.tx.execute("DELETE FROM project_notify_event WHERE project_id = ?1", [project])?;
        for event in &events {
            // A name this build's column does not admit is dropped rather than refused: the plugin's
            // catalog and the column's are the same thirteen, and a row that is neither is a value
            // nothing was ever going to fire for.
            if !EVENT_NAMES_THE_BODY_REPORTS.contains(&event.as_str()) {
                continue;
            }
            ctx.tx.execute(
                "INSERT OR IGNORE INTO project_notify_event \
                     (project_id, event, created_at, updated_at) \
                 VALUES (?1, ?2, strftime('%Y-%m-%dT%H:%M:%SZ','now'), \
                     strftime('%Y-%m-%dT%H:%M:%SZ','now'))",
                rusqlite::params![project, event],
            )?;
        }
    }

    Ok(Carried { targets: shelf.len(), projects: touched })
}

/// The thirteen a project may report, frozen against the column's own `CHECK` — an event the plugin
/// held that is not one of these is dropped rather than taking the step down.
const EVENT_NAMES_THE_BODY_REPORTS: &[&str] = &[
    "task.created",
    "task.status_changed",
    "task.done",
    "task.rejected",
    "task.assigned",
    "task.moved",
    "task.deleted",
    "decision.accepted",
    "decision.rejected",
    "comment.added",
    "comment.removed",
    "task.due",
    "task.due_tomorrow",
];

/// Put one connection on the device's shelf and hand back its id. `nth` numbers it within its kind, so
/// a device carrying two Slack channels reads as `Slack` and `Slack 2` rather than as one name twice.
/// `connection` is the relay's five values for a mail target, and the webhook alone for a slack one.
fn raise_target(ctx: &Ctx<'_>, kind: &str, nth: usize, connection: &[String]) -> Result<i64> {
    let name = match (kind, nth) {
        ("slack", 1) => "Slack".to_string(),
        ("slack", n) => format!("Slack {n}"),
        (_, 1) => "Mail".to_string(),
        (_, n) => format!("Mail {n}"),
    };
    // The first one carried is where a project made after this starts out (`AMB-D-885`), and a device
    // that already marked one keeps its mark: the partial index cannot say "at most one true", so the
    // mark is only laid where nothing carries it.
    let marked: bool =
        ctx.tx.prepare("SELECT 1 FROM notify_target WHERE is_default = 1")?.exists([])?;
    let empty = String::new();
    let value = |n: usize| connection.get(n).unwrap_or(&empty).clone();
    let (host, port, user, from) = match kind {
        "slack" => (None, None, None, None),
        _ => (
            Some(value(0)),
            value(1).parse::<i64>().ok(),
            Some(value(2)),
            Some(value(3)),
        ),
    };
    ctx.tx.execute(
        "INSERT INTO notify_target \
             (kind, name, is_default, smtp_host, smtp_port, smtp_user, mail_from, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, strftime('%Y-%m-%dT%H:%M:%SZ','now'), \
             strftime('%Y-%m-%dT%H:%M:%SZ','now'))",
        rusqlite::params![kind, name, i64::from(!marked), host, port, user, from],
    )?;
    let id = ctx.tx.last_insert_rowid();
    let (field, held) = match kind {
        "slack" => ("webhook_url", value(0)),
        _ => ("smtp_password", value(4)),
    };
    if !held.is_empty() {
        ctx.tx.execute(
            "INSERT OR IGNORE INTO secret \
                 (project_id, area, owner_id, field_key, value, created_at, updated_at) \
             VALUES (NULL, 'notify', ?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%SZ','now'), \
                 strftime('%Y-%m-%dT%H:%M:%SZ','now'))",
            rusqlite::params![id, field, held],
        )?;
    }
    Ok(id)
}

/// This project's notification row, raised or brought level with what the plugin held. `mail_to` is left
/// alone where the plugin named nobody — an empty one means "the relay's own account", which is what the
/// row already says.
fn settle_project_notify(
    ctx: &Ctx<'_>,
    project: i64,
    enabled: bool,
    mail_to: Option<&str>,
) -> Result<()> {
    ctx.tx.execute(
        "INSERT INTO project_notify (project_id, enabled, mail_to, created_at, updated_at) \
         VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%SZ','now'), \
             strftime('%Y-%m-%dT%H:%M:%SZ','now')) \
         ON CONFLICT(project_id) DO UPDATE SET \
             enabled = excluded.enabled, \
             mail_to = CASE WHEN excluded.mail_to = '' THEN project_notify.mail_to \
                            ELSE excluded.mail_to END, \
             updated_at = excluded.updated_at",
        rusqlite::params![project, i64::from(enabled), mail_to.unwrap_or_default()],
    )?;
    Ok(())
}

/// v41: the Viewer's switch, and the moment it last placed anything (`AMB-D-884`).
fn add_the_viewers_switch(ctx: &Ctx<'_>) -> Result<()> {
    ctx.tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS viewer_switch (\
             id INTEGER PRIMARY KEY CHECK (id = 1) NOT NULL, \
             sending INTEGER CHECK(sending IN (0, 1)) NOT NULL\
         );",
    )?;
    let already: bool = ctx
        .tx
        .prepare("SELECT 1 FROM pragma_table_info('viewer_send') WHERE name = 'last_placed_at'")?
        .exists([])?;
    if !already {
        ctx.tx.execute_batch("ALTER TABLE viewer_send ADD COLUMN last_placed_at TEXT;")?;
    }
    Ok(())
}

/// v23: give the change feed the window each instruction belongs to (`AMB-D-582`), so a reader closed to
/// one project can be handed its own changes — a question the row itself cannot answer once it is gone.
///
/// Probed rather than bare, for the reason [`add_outbox_project`] gives: a store handed the table whole
/// by today's genesis already has the column, and a bare `ALTER TABLE … ADD COLUMN` would fail on exactly
/// those with `duplicate column name`.
///
/// **The rows already in the feed stay unstamped, and the store says how far that reaches.** There is
/// nothing to derive them from: a change is attributed from what the write door declared it touched, and
/// no build before this one wrote that down — the rows a deletion names are gone, and a re-homed row
/// names only where it landed. Backfilling from the live rows would therefore be a guess that is silently
/// wrong on exactly the changes a carrier most needs. So the watermark records where stamping begins, and
/// a window whose cursor is below it is told its cursor is gone rather than handed a page with holes in
/// it. No window can hold such a cursor yet — the road that reads the feed from one arrives with this
/// column — so this costs nobody a reconcile in practice; it is what keeps the silent hole from existing.
fn add_feed_project(ctx: &Ctx<'_>) -> Result<()> {
    let held: i64 = ctx.tx.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('change_feed') WHERE name = 'project'",
        [],
        |r| r.get(0),
    )?;
    if held == 0 {
        // Frozen text, like every step's: a nullable integer, whatever the registry names the kind later.
        ctx.tx.execute_batch("ALTER TABLE change_feed ADD COLUMN project BIGINT;")?;
    }
    let head: i64 = ctx.tx.query_row("SELECT COALESCE(MAX(id), 0) FROM change_feed", [], |r| r.get(0))?;
    if head > 0 {
        ctx.tx.execute(
            "INSERT INTO store_meta (key, value) VALUES ('change_feed_windows_from', ?1) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [head.to_string()],
        )?;
    }
    Ok(())
}

/// v17: build the word index for a store whose records predate it. It is exactly the rebuild any repair
/// would run (`AMB-D-450` — the index holds no truth of its own), so there is nothing here for the chain
/// to freeze: a store carrying no text ends with an empty index, which is what an empty store means.
fn fill_the_word_index(ctx: &Ctx<'_>) -> Result<()> {
    super::search::rebuild(ctx.tx)?;
    Ok(())
}

/// v4: the lint-hook question stopped being one per project and became one for the device
/// (`crate::hooks`), so the `hook_consent` table has no one left to answer for. Dropping it would throw
/// away an answer the user already gave; this carries it across, and it is a `Custom` step because the
/// answer's new home is `config.json` beside the store rather than a column in it.
///
/// **The fold: any `yes` wins.** The rows are the same person answering the same question in several
/// places, and consent is to the lint as a feature — so one `yes` is that person having said yes to it.
/// Rows that are all `no` fold to `no`; no rows at all is the unanswered state and stays unanswered,
/// which is what keeps a store that was never asked from being treated as having refused.
///
/// **Each `no` also survives as an opt-out.** A device-wide `yes` would otherwise install into the very
/// repositories that refused, at the first startup after the upgrade — the fold must not turn a refusal
/// into its opposite, so every `no` row becomes a `hook_optout` row and the repository stays as the user
/// left it. Under a folded `no` the rows are redundant but harmless, and writing them unconditionally
/// keeps this step one statement rather than a branch.
///
/// Everything here names its columns and its config key in frozen text, per this module's contract: the
/// step must keep meaning what it meant, whatever the typed layer is called tomorrow. A config that
/// cannot be read is left to its defaults rather than failing the migration — an unreadable config is
/// one the user's own next write repairs, and refusing to migrate the store over it would be the worse
/// of the two outcomes.
fn fold_hook_consent_to_device(ctx: &Ctx<'_>) -> Result<()> {
    // A store that predates the table has nothing to fold. `IF NOT EXISTS` rather than a probe: the two
    // shapes then take the same path out.
    ctx.tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS hook_consent (project_id INTEGER PRIMARY KEY, answer TEXT);
         CREATE TABLE IF NOT EXISTS hook_optout (project_id INTEGER PRIMARY KEY);
         INSERT OR IGNORE INTO hook_optout (project_id)
             SELECT project_id FROM hook_consent WHERE answer = 'no';",
    )?;
    let answers: Vec<String> = {
        let mut stmt = ctx.tx.prepare("SELECT answer FROM hook_consent")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.filter_map(|r| r.ok()).collect()
    };
    if let Some(folded) = fold_answers(&answers) {
        write_config_hook_consent(ctx.base_dir, folded);
    }
    ctx.tx.execute_batch("DROP TABLE hook_consent;")?;
    Ok(())
}

/// The fold itself, apart from the store so it can be tested as the rule it is: any `yes` is a yes, any
/// answer at all with no `yes` is a no, and nothing answered is `None` (leave the device unasked). An
/// answer the old `CHECK` should have refused is not an answer and takes no part.
fn fold_answers(answers: &[String]) -> Option<&'static str> {
    if answers.iter().any(|a| a == "yes") {
        return Some("yes");
    }
    answers.iter().any(|a| a == "no").then_some("no")
}

/// Put the folded answer in `config.json` under `hook_consent`, leaving every other key exactly as it
/// was. Read-modify-write on the JSON rather than through `crate::config::Config`, for the reason the
/// module doc gives: a step is frozen, and a struct is not.
fn write_config_hook_consent(base_dir: &Path, answer: &str) {
    let path = base_dir.join("config.json");
    let mut doc: serde_json::Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    let Some(obj) = doc.as_object_mut() else { return };
    obj.insert("hook_consent".to_string(), serde_json::Value::String(answer.to_string()));
    if let Ok(text) = serde_json::to_string_pretty(&doc) {
        let _ = crate::store::write_atomic(&path, text.as_bytes());
    }
}

/// v6: add `task.status_changed_at` — **only where it is missing**, which is the one thing this step
/// cannot say in plain SQL (`ALTER TABLE … ADD COLUMN` on a column that is already there is an error, and
/// it would take the whole migration down with it).
///
/// Both shapes are out there, and neither is a mistake in the store. The column was declared in the
/// registry two versions before it had a step, so for that window every *new* store was born with it (a
/// fresh store is created from the registry) while every *existing* one stayed without — the version a
/// store carries does not tell the two apart. Asking the table is the only way to know.
///
/// This is not the presence-guarded diff the chain exists to replace (`AMB-D-231`): that was a pile of
/// `IF EXISTS` operations replayed on every open, standing in for a history. This is one numbered step,
/// run once at one version, repairing a window that is closed and dated. What it must never become is a
/// habit — a column and the step that carries it belong in the same change.
fn add_task_status_clock(ctx: &Ctx<'_>) -> Result<()> {
    let held: i64 = ctx.tx.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('task') WHERE name = 'status_changed_at'",
        [],
        |r| r.get(0),
    )?;
    if held == 0 {
        // Frozen text, like every step's: the `CHECK` is the instant form the column admitted when this
        // was written, whatever the registry calls it later.
        ctx.tx.execute_batch(
            "ALTER TABLE task ADD COLUMN status_changed_at TEXT \
                 CHECK(status_changed_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z');",
        )?;
    }
    Ok(())
}

/// Whether `table` is in this store at all — what every step touching a table the registry no longer
/// declares has to ask first (`AMB-D-884`).
///
/// A step older than v43 may name one of the plugin mechanism's tables, and genesis builds a store from
/// **today's** registry, which no longer declares them. So a store born before such a step reaches it
/// without the table the step was written against: it has nothing to carry, and saying so is the honest
/// answer rather than a failure. A store that does have it — one written by a build from before the
/// registry moved — is the one the step still exists for.
fn table_is_here(tx: &rusqlite::Transaction<'_>, table: &str) -> Result<bool> {
    let held: i64 = tx.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [table],
        |r| r.get(0),
    )?;
    Ok(held > 0)
}

/// v11: give the outbox the project column the fan-out routes on (`AMB-D-405`).
///
/// **Why this is not one `ALTER TABLE`.** The outbox itself arrived after the baseline, so a store older
/// than the table is handed it whole by genesis — built from today's registry, `project` included — and a
/// bare `ALTER TABLE … ADD COLUMN` would then fail with `duplicate column name` on exactly the oldest
/// stores. The probe is what makes one step serve both shapes: the store that has the column was born with
/// it, and the store that does not is the one this step exists for. Same shape as v6's, for the same
/// reason.
///
/// **The table itself is probed too**, as [`add_queue_project`]'s is. Since v44 the outbox is spelled
/// `outbox`, so genesis no longer hands a store older than the table one under this name — a store below
/// v4 arrives here with no `plugin_outbox` at all, and the column it would gain is already on the
/// `outbox` genesis gave it.
fn add_outbox_project(ctx: &Ctx<'_>) -> Result<()> {
    if !table_is_here(ctx.tx, "plugin_outbox")? {
        return Ok(());
    }
    let held: i64 = ctx.tx.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('plugin_outbox') WHERE name = 'project'",
        [],
        |r| r.get(0),
    )?;
    if held == 0 {
        // Frozen text, like every step's: a nullable integer, whatever the registry names the kind later.
        ctx.tx.execute_batch("ALTER TABLE plugin_outbox ADD COLUMN project BIGINT;")?;
    }
    Ok(())
}

/// v12: give a queue row the project its event was fanned out for (`AMB-D-405`).
///
/// Probed rather than bare, for the same reason [`add_outbox_project`] is: the queue arrived after the
/// baseline too, so the oldest stores are handed the table whole by genesis — `project` included — and a
/// bare `ALTER TABLE … ADD COLUMN` would fail on exactly those with `duplicate column name`.
fn add_queue_project(ctx: &Ctx<'_>) -> Result<()> {
    if !table_is_here(ctx.tx, "plugin_queue")? {
        return Ok(());
    }
    let held: i64 = ctx.tx.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('plugin_queue') WHERE name = 'project'",
        [],
        |r| r.get(0),
    )?;
    if held == 0 {
        // Frozen text, like every step's: a nullable integer, whatever the registry names the kind later.
        ctx.tx.execute_batch("ALTER TABLE plugin_queue ADD COLUMN project BIGINT;")?;
    }
    Ok(())
}

/// v13: carry the vanished record's shape on the two tables a deletion travels through (`AMB-D-407`).
///
/// Probed rather than bare, for the reason [`add_outbox_project`] gives: both tables arrived after the
/// baseline, so the oldest stores are handed them whole by genesis — `record` included — and a bare
/// `ALTER TABLE … ADD COLUMN` would fail on exactly those with `duplicate column name`.
fn add_gone_record(ctx: &Ctx<'_>) -> Result<()> {
    for table in ["plugin_outbox", "plugin_queue"] {
        if !table_is_here(ctx.tx, table)? {
            continue;
        }
        let held: i64 = ctx.tx.query_row(
            "SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name = 'record'",
            [table],
            |r| r.get(0),
        )?;
        if held == 0 {
            // Frozen text, like every step's: a nullable text column, whatever the registry names the
            // kind later.
            ctx.tx.execute(&format!("ALTER TABLE {table} ADD COLUMN record TEXT"), [])?;
        }
    }
    Ok(())
}

/// v14: name the record a vanished child hung on, on the two tables a deletion travels through
/// (`AMB-D-407`).
///
/// Probed rather than bare, for the reason [`add_outbox_project`] gives.
fn add_parent(ctx: &Ctx<'_>) -> Result<()> {
    for table in ["plugin_outbox", "plugin_queue"] {
        if !table_is_here(ctx.tx, table)? {
            continue;
        }
        let held: i64 = ctx.tx.query_row(
            "SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name = 'parent'",
            [table],
            |r| r.get(0),
        )?;
        if held == 0 {
            // Frozen text, like every step's: a nullable integer, whatever the registry names the kind
            // later.
            ctx.tx.execute(&format!("ALTER TABLE {table} ADD COLUMN parent BIGINT"), [])?;
        }
    }
    Ok(())
}

/// The three settings tables as they stood at v42, the last version that had them — frozen text, like
/// every step's, and written here because genesis no longer raises them (`AMB-D-884`).
///
/// **A store older than v15 needs them raised before anything can be carried into them.** Genesis builds
/// from today's registry, which no longer declares them, so a store from before they existed now arrives
/// at v15 with nowhere to put what `plugin-secrets.json` holds — and v42, which moves what the four
/// official plugins held into the body, would then find nothing and the credentials would be gone.
/// Raising them here is what keeps that upgrade whole; v43 takes them away again once everything worth
/// keeping is in the body.
///
/// The `project_id` is the opened form v24 arrives at. A table raised here is raised opened, so v24 finds
/// nothing left to rewrite and passes over it.
const PLUGIN_SETTINGS_TABLES: &str = "\
CREATE TABLE IF NOT EXISTS plugin_config (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    project_id BIGINT REFERENCES project(id) ON DELETE CASCADE ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    plugin TEXT NOT NULL DEFAULT '',
    field_key TEXT NOT NULL DEFAULT '',
    value TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS plugin_secret (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    project_id BIGINT REFERENCES project(id) ON DELETE CASCADE ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    plugin TEXT NOT NULL DEFAULT '',
    field_key TEXT NOT NULL DEFAULT '',
    value TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS plugin_enable (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    project_id BIGINT REFERENCES project(id) ON DELETE CASCADE ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    plugin TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL DEFAULT ''
);
CREATE UNIQUE INDEX IF NOT EXISTS plugin_config_triple ON plugin_config(project_id, plugin, field_key);
CREATE UNIQUE INDEX IF NOT EXISTS plugin_secret_triple ON plugin_secret(project_id, plugin, field_key);
CREATE UNIQUE INDEX IF NOT EXISTS plugin_enable_pair ON plugin_enable(project_id, plugin);
";

/// v15: carry a plugin's settings and secrets from the user area into each project's rows (`AMB-D-434`),
/// and take the two user-area homes away.
///
/// Everything here names its tables, columns and JSON keys in frozen text, per this module's contract.
/// The instant stamped on a carried row is SQLite's own `strftime` in the audit columns' format, not a
/// helper this crate could reshape later.
///
/// **What is deliberately not rolled back.** The row writes ride the step's transaction; removing
/// `config.json`'s plugin key and deleting `plugin-secrets.json` cannot — a file is not transactional.
/// They are done last, after the rows are in hand, so an interruption leaves a readable copy of what was
/// already carried rather than a value that exists nowhere. Residue in the other direction (files that
/// outlive a commit) is inert: nothing reads either home after this build.
fn move_plugin_settings_into_the_store(ctx: &Ctx<'_>) -> Result<()> {
    // Raised first, because genesis no longer does (PLUGIN_SETTINGS_TABLES): a store older than these
    // tables would otherwise have nowhere to carry the two homes to, and the credentials in them would go
    // with the files at the end of this step.
    ctx.tx.execute_batch(PLUGIN_SETTINGS_TABLES)?;

    let projects: Vec<i64> = {
        let mut stmt = ctx.tx.prepare("SELECT id FROM project")?;
        let rows = stmt.query_map([], |r| r.get::<_, i64>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };

    // `OR IGNORE` is what lets a machine-wide default stand down where a project answered for itself:
    // the `(project_id, plugin, field_key)` unique index refuses the second row, so the project's own
    // value — the closer of the two answers — is the one left standing.
    for (table, values) in [
        ("plugin_config", read_user_area_map(&ctx.base_dir.join("config.json"), Some("plugin_config"))),
        ("plugin_secret", read_user_area_map(&ctx.base_dir.join("plugin-secrets.json"), None)),
    ] {
        let sql = format!(
            "INSERT OR IGNORE INTO {table}(project_id, plugin, field_key, value, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, strftime('%Y-%m-%dT%H:%M:%SZ','now'), strftime('%Y-%m-%dT%H:%M:%SZ','now'))"
        );
        let mut stmt = ctx.tx.prepare(&sql)?;
        for (plugin, key, value) in values {
            for project in &projects {
                stmt.execute(rusqlite::params![project, &plugin, &key, &value])?;
            }
        }
    }

    drop_config_plugin_key(ctx.base_dir);
    let _ = std::fs::remove_file(ctx.base_dir.join("plugin-secrets.json"));
    Ok(())
}

/// The `{ "<plugin>": { "<key>": "<value>" } }` document both user-area homes were, flattened to
/// `(plugin, key, value)`. `key` names the field to read it out of when the map is nested inside a larger
/// document (`config.json`); `None` is the whole file (`plugin-secrets.json`). A file that is absent,
/// unreadable or not of that shape carries nothing — a store with no plugin settings is the ordinary case,
/// and refusing to migrate over a malformed preferences file would be the worse of the two outcomes.
fn read_user_area_map(path: &Path, field: Option<&str>) -> Vec<(String, String, String)> {
    let Some(doc) = std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
    else {
        return Vec::new();
    };
    let map = match field {
        Some(name) => doc.get(name),
        None => Some(&doc),
    };
    let Some(map) = map.and_then(|v| v.as_object()) else { return Vec::new() };
    let mut out = Vec::new();
    for (plugin, fields) in map {
        let Some(fields) = fields.as_object() else { continue };
        for (key, value) in fields {
            if let Some(value) = value.as_str() {
                out.push((plugin.clone(), key.clone(), value.to_string()));
            }
        }
    }
    out
}

/// Take the `plugin_config` key out of `config.json`, leaving every other key exactly as it was — the
/// read-modify-write twin of [`write_config_hook_consent`], and frozen for the same reason.
fn drop_config_plugin_key(base_dir: &Path) {
    let path = base_dir.join("config.json");
    let Some(mut doc) = std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
    else {
        return;
    };
    let Some(obj) = doc.as_object_mut() else { return };
    if obj.remove("plugin_config").is_none() {
        return;
    }
    if let Ok(text) = serde_json::to_string_pretty(&doc) {
        let _ = crate::store::write_atomic(&path, text.as_bytes());
    }
}

/// v9: widen `task.status`'s closed set by one value (`AMB-D-397`).
///
/// **Why this is not SQL.** SQLite has no `ALTER TABLE … DROP CONSTRAINT`; the documented way to change a
/// `CHECK` is to build a new table, copy the rows, drop the old one and rename — and that path is closed
/// here. Enforcement is on (`super::engine::init`), six child tables reference `task` with
/// `ON DELETE CASCADE`, and dropping a referenced table performs an implicit `DELETE` that fires those
/// actions: the rebuild would take every comment, dependency, dimension assignment, decision link and
/// commit anchor with it. The escape SQLite prescribes — `PRAGMA foreign_keys = OFF` around the swap — is
/// a no-op inside a transaction, and a step *is* a transaction (that is what commits the version stamp
/// with the change). So the table is left exactly where it is and only its declaration is rewritten.
///
/// **Why the text is read rather than written.** A step's SQL is normally frozen text, but the whole
/// declaration cannot be: `status_changed_at` reaches a store either as a column of its birth
/// `CREATE TABLE` (registry order) or appended by v6's `ALTER TABLE`, so two stores at the same version
/// legitimately carry the same columns in different order. Writing one fixed declaration over both would
/// make one of them describe a table that is not there. What *is* frozen is the clause: the closed set
/// [`enum_col`](super::schema) emits has been one string since the baseline, so the step takes the store's
/// own declaration and replaces that clause alone — everything else, column order included, survives
/// untouched. A store whose declaration does not carry it is refused rather than guessed at.
///
/// The rewrite is checked both ways round it: the column list before and after must be identical (this
/// changes a constraint, never the shape), and `writable_schema` is shut again before anything else can
/// fail, because it is connection state that would outlive this step's rolled-back transaction.
fn admit_rejected_task_status(ctx: &Ctx<'_>) -> Result<()> {
    /// The closed set as every store from the baseline on declares it — frozen text, like every step's.
    const NARROW: &str = "CHECK(status IN ('', 'todo', 'in_progress', 'done', 'blocked'))";
    /// The same set with the new terminal in it.
    const WIDE: &str = "CHECK(status IN ('', 'todo', 'in_progress', 'done', 'blocked', 'rejected'))";

    let declared: String = ctx.tx.query_row(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'task'",
        [],
        |r| r.get(0),
    )?;
    if declared.contains(WIDE) {
        // Already wide: a store born from a registry that carries the value, stamped back to an earlier
        // version. Nothing to widen, and nothing wrong.
        return Ok(());
    }
    if !declared.contains(NARROW) {
        return Err(super::StoreEngineError::UnrecognisedDdl { table: "task", expected: NARROW });
    }
    let widened = declared.replace(NARROW, WIDE);

    let before = column_names(ctx.tx, "task")?;
    ctx.tx.execute_batch("PRAGMA writable_schema = ON;")?;
    let wrote = ctx.tx.execute(
        "UPDATE sqlite_master SET sql = ?1 WHERE type = 'table' AND name = 'task'",
        [&widened],
    );
    // `RESET` both shuts the door and drops the connection's parsed schema, so the very next statement
    // sees the widened `CHECK` instead of the one this connection read at open.
    ctx.tx.execute_batch("PRAGMA writable_schema = RESET;")?;
    wrote?;
    let after = column_names(ctx.tx, "task")?;
    if before != after {
        return Err(super::StoreEngineError::UnrecognisedDdl { table: "task", expected: NARROW });
    }
    Ok(())
}

/// v48: the decision's closed set loses a value and renames another — `proposed` / `accepted` /
/// `rejected` becomes `decided` / `rejected` (`AMB-D-918`).
///
/// **The declaration first, the rows second, one transaction.** SQLite checks a `CHECK` on write and
/// never on the rows already there, so narrowing the set while `accepted` is still written in the
/// column is safe — and it is the only order that works, because the `UPDATE` that writes `decided`
/// would be refused by the set it is moving out of. Both halves ride the step's transaction, so a
/// store never comes to rest holding one without the other.
///
/// **This is v9's procedure met a fourth time, copied rather than called.** SQLite has no
/// `ALTER TABLE … DROP CONSTRAINT`, and the rebuild-and-swap its documentation prescribes is closed for
/// the reason [`admit_rejected_task_status`] gives at length — enforcement is on and four tables
/// reference `decision`, so dropping it would fire them. A step is frozen at the meaning it had when it
/// was written, so it names its own clause in its own text: folded into a helper, an edit to that
/// helper would reach back into stores migrated years ago. What is *not* frozen is the declaration
/// around the clause — `draft` reaches a store either from its birth `CREATE TABLE` or from v47's
/// `ALTER TABLE`, so two stores at this version carry the same columns in a different order, which is
/// why the text is read rather than written.
///
/// **Where each old value lands.** `accepted` is `decided` under a new name: same rows, same
/// `decided_at` / `decided_by`, nothing about them reconsidered. `proposed` goes to `rejected`, which
/// is the only honest home left for it — `draft` was seeded `0` by v47, so a proposal carried over as
/// `decided` would read as a settled policy nobody settled, and one carried over as a draft would be a
/// writing nobody is going to finish. A store where the old build never rejected anything has no
/// `proposed` row to move, and the `UPDATE` touches nothing.
fn fold_the_proposal_away(ctx: &Ctx<'_>) -> Result<()> {
    /// The closed set as every store from the baseline on declares it — frozen text, like every step's.
    const NARROW: &str = "CHECK(status IN ('', 'proposed', 'accepted', 'rejected'))";
    /// The same column with the two values that outlive the acceptance.
    const WIDE: &str = "CHECK(status IN ('', 'decided', 'rejected'))";

    let declared: String = ctx.tx.query_row(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'decision'",
        [],
        |r| r.get(0),
    )?;
    if !declared.contains(WIDE) {
        // Not already folded: a store born from a registry that carries the new set, stamped back to an
        // earlier version, is the one that arrives here with nothing to rewrite.
        if !declared.contains(NARROW) {
            return Err(super::StoreEngineError::UnrecognisedDdl {
                table: "decision",
                expected: NARROW,
            });
        }
        let folded = declared.replace(NARROW, WIDE);

        let before = column_names(ctx.tx, "decision")?;
        ctx.tx.execute_batch("PRAGMA writable_schema = ON;")?;
        let wrote = ctx.tx.execute(
            "UPDATE sqlite_master SET sql = ?1 WHERE type = 'table' AND name = 'decision'",
            [&folded],
        );
        // `RESET` both shuts the door and drops the connection's parsed schema, so the `UPDATE` below
        // sees the new set instead of the one this connection read at open.
        ctx.tx.execute_batch("PRAGMA writable_schema = RESET;")?;
        wrote?;
        let after = column_names(ctx.tx, "decision")?;
        if before != after {
            return Err(super::StoreEngineError::UnrecognisedDdl {
                table: "decision",
                expected: NARROW,
            });
        }
    }

    ctx.tx.execute_batch(
        "UPDATE decision SET status = 'decided' WHERE status = 'accepted';
         UPDATE decision SET status = 'rejected' WHERE status = 'proposed';",
    )?;
    Ok(())
}

/// v34: widen `dimension.cardinality`'s closed set by one value (`AMB-D-826`).
///
/// **Why this is not SQL, and not a rebuild either.** It is v9's case on another table: SQLite has no
/// `ALTER TABLE … DROP CONSTRAINT`, and the rebuild-and-swap its documentation prescribes is closed for
/// the reason [`admit_rejected_task_status`] gives at length — enforcement is on, three tables reference
/// `dimension` (`dimension_value`, `task_dimension_value`, `decision_dimension_value`), and dropping a
/// referenced table performs an implicit `DELETE` that fires their `RESTRICT`. So the table is left where
/// it is and only its declaration is rewritten.
///
/// **The clause is frozen, the declaration around it is not.** `applies_to` reaches a store either as a
/// column of its birth `CREATE TABLE` (registry order) or appended by v32's `ALTER TABLE`, so two stores
/// at this version legitimately carry the same columns in a different order — the same reason v9 reads the
/// declaration rather than writing one. What is frozen is the clause [`enum_col`](super::schema) emits,
/// which has read the same since the baseline. A store that does not carry it is refused rather than
/// guessed at.
///
/// The rewrite is checked both ways round it, as v9's is: the column list before and after must be
/// identical, and `writable_schema` is shut before anything else can fail, since it is connection state
/// that would outlive this step's rolled-back transaction.
fn admit_multi_cardinality(ctx: &Ctx<'_>) -> Result<()> {
    /// The closed set as every store from the baseline on declares it — frozen text, like every step's.
    const NARROW: &str = "CHECK(cardinality IN ('', 'single'))";
    /// The same set with the axis's other answer in it.
    const WIDE: &str = "CHECK(cardinality IN ('', 'single', 'multi'))";

    let declared: String = ctx.tx.query_row(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'dimension'",
        [],
        |r| r.get(0),
    )?;
    if declared.contains(WIDE) {
        // Already wide: a store born from a registry that carries the value, stamped back to an earlier
        // version. Nothing to widen, and nothing wrong.
        return Ok(());
    }
    if !declared.contains(NARROW) {
        return Err(super::StoreEngineError::UnrecognisedDdl { table: "dimension", expected: NARROW });
    }
    let widened = declared.replace(NARROW, WIDE);

    let before = column_names(ctx.tx, "dimension")?;
    ctx.tx.execute_batch("PRAGMA writable_schema = ON;")?;
    let wrote = ctx.tx.execute(
        "UPDATE sqlite_master SET sql = ?1 WHERE type = 'table' AND name = 'dimension'",
        [&widened],
    );
    // `RESET` both shuts the door and drops the connection's parsed schema, so the very next statement
    // sees the widened `CHECK` instead of the one this connection read at open.
    ctx.tx.execute_batch("PRAGMA writable_schema = RESET;")?;
    wrote?;
    let after = column_names(ctx.tx, "dimension")?;
    if before != after {
        return Err(super::StoreEngineError::UnrecognisedDdl { table: "dimension", expected: NARROW });
    }
    Ok(())
}

/// v35: an axis whose values can be closed (`AMB-D-829`) — one role to nominate it, one flag per value
/// to hold the answer.
///
/// **Two writes, one step, because they are one meaning.** The role without the column nominates an axis
/// for something no value can say, and the column without the role is a flag no door would ever set. A
/// store that carried one and not the other would be a shape this build has no name for.
///
/// **The role half is v9's case, met a third time.** SQLite has no `ALTER TABLE … DROP CONSTRAINT`, and
/// the rebuild-and-swap its documentation prescribes is closed here for the reason
/// [`admit_rejected_task_status`] gives at length — enforcement is on and three tables reference
/// `dimension` with `RESTRICT`, so dropping it would fire them. So the declaration alone is rewritten,
/// checked both ways round, with `writable_schema` shut before anything else can fail.
///
/// **The clause is frozen; this is a copy of v34's procedure and not a call into it.** A step is frozen
/// at the meaning it had when it was written, so it names its own clause in its own text: fold the three
/// rewrites into one helper and an edit to that helper would silently reach back into stores migrated
/// years ago. What is not frozen is the declaration around the clause — `applies_to` reaches a store
/// either from its birth `CREATE TABLE` or from v32's `ALTER TABLE`, so two stores at this version carry
/// the same columns in a different order, which is why the text is read rather than written.
///
/// **The column half needs no backfill.** `closed` is a `BOOLEAN NOT NULL DEFAULT 0`, and `0` is exactly
/// what every value in an upgrading store means: none of them was ever closed, because nothing could
/// close one. That parts it from v32, whose `''` sentinel was no value a reader could hydrate.
fn let_a_value_be_closed(ctx: &Ctx<'_>) -> Result<()> {
    /// The closed set as every store from the baseline on declares it — frozen text, like every step's.
    const NARROW: &str = "CHECK(role IN ('', 'none', 'time_axis'))";
    /// The same set with the closable nomination in it.
    const WIDE: &str = "CHECK(role IN ('', 'none', 'time_axis', 'closable'))";

    let declared: String = ctx.tx.query_row(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'dimension'",
        [],
        |r| r.get(0),
    )?;
    if declared.contains(NARROW) {
        let widened = declared.replace(NARROW, WIDE);
        let before = column_names(ctx.tx, "dimension")?;
        ctx.tx.execute_batch("PRAGMA writable_schema = ON;")?;
        let wrote = ctx.tx.execute(
            "UPDATE sqlite_master SET sql = ?1 WHERE type = 'table' AND name = 'dimension'",
            [&widened],
        );
        // `RESET` both shuts the door and drops the connection's parsed schema, so the very next
        // statement sees the widened `CHECK` instead of the one this connection read at open.
        ctx.tx.execute_batch("PRAGMA writable_schema = RESET;")?;
        wrote?;
        let after = column_names(ctx.tx, "dimension")?;
        if before != after {
            return Err(super::StoreEngineError::UnrecognisedDdl {
                table: "dimension",
                expected: NARROW,
            });
        }
    } else if !declared.contains(WIDE) {
        // Neither shape: a declaration this step has no name for, refused rather than guessed at. Already
        // wide is the other way here — a store born from a registry that carries the value, stamped back
        // to an earlier version — and there is nothing to widen and nothing wrong.
        return Err(super::StoreEngineError::UnrecognisedDdl {
            table: "dimension",
            expected: NARROW,
        });
    }

    // The value's half. Frozen text, as every step's is: the registry may rename the column tomorrow,
    // and what this step added must keep meaning what it meant.
    ctx.tx.execute_batch(
        "ALTER TABLE dimension_value ADD COLUMN closed BOOLEAN NOT NULL DEFAULT 0 \
             CHECK(closed IN (0, 1));",
    )?;
    Ok(())
}

/// A table's columns, in physical order — the invariant every declaration rewrite holds itself to, since
/// a rewritten declaration that changed the shape would be a corrupted store rather than a migrated one.
fn column_names(tx: &Transaction<'_>, table: &str) -> Result<Vec<String>> {
    let mut stmt = tx.prepare("SELECT name FROM pragma_table_info(?1) ORDER BY cid")?;
    let names =
        stmt.query_map([table], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(names)
}

/// The `ON DELETE` clause a concept reference carried up to v9, and the one v10 leaves it with — frozen
/// text, like every step's. Each carries the whole tail of the declaration `fk!` emitted, not the two
/// words alone, so a rewrite can only land on a reference's clause and never on some other `CASCADE`.
const REFERENCE_CASCADES: &str = "ON DELETE CASCADE ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED";
/// The same clause, restricted (`AMB-D-403`).
const REFERENCE_RESTRICTS: &str =
    "ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED";

/// The tables v10 rewrites, and how many references each of them declared. The count is what makes the
/// rewrite exact: a table that has grown a reference since would otherwise have that one changed too,
/// silently and outside what the decision named. What is deliberately absent is Amenbo's own settings for
/// a project — `plugin_config`, `plugin_enable`, `hook_optout` — which keep their cascade.
const RESTRICTED_TABLES: &[(&str, usize)] = &[
    ("task_comment", 1),
    ("decision_comment", 1),
    ("task_dependency", 2),
    ("task_commit", 1),
    ("decision_task_link", 2),
    ("decision_edge", 2),
    ("dimension_value", 1),
    ("task_dimension_value", 3),
];

/// v10: hold the rows that stand for a concept to `RESTRICT` (`AMB-D-403`).
///
/// **Why this is not SQL, and not a rebuild either.** SQLite has no `ALTER TABLE … DROP CONSTRAINT`, and
/// the rebuild-and-swap its documentation prescribes is closed for the reason [`admit_rejected_task_status`]
/// gives at length: dropping a referenced table performs an implicit `DELETE` that fires the very actions
/// being changed, and the `PRAGMA foreign_keys = OFF` escape is a no-op inside the transaction a step is.
/// So each table stays where it is and only its declaration is rewritten — the same handle v9 used, on a
/// different clause.
///
/// **Read everything before writing anything.** Every table is recognised first, and a store that does not
/// declare what this step expects is refused with nothing written — a half-restricted store would carry a
/// version stamp saying the whole set had moved. A table already restricted is passed over rather than
/// refused: a store born from a registry that carries the clause, stamped back to an earlier version, has
/// nothing left for this step to do.
///
/// The check on the way out is the same as v9's: the column list before and after must be identical, since
/// this changes a constraint and never the shape. It runs after `writable_schema` is shut, which is both
/// where the connection re-parses what was written and where that door has to close regardless.
fn restrict_the_concept_references(ctx: &Ctx<'_>) -> Result<()> {
    let mut rewrites = Vec::new();
    for (table, references) in RESTRICTED_TABLES {
        let declared: String = ctx.tx.query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |r| r.get(0),
        )?;
        if !declared.contains(REFERENCE_CASCADES)
            && declared.matches(REFERENCE_RESTRICTS).count() == *references
        {
            continue;
        }
        if declared.matches(REFERENCE_CASCADES).count() != *references {
            return Err(super::StoreEngineError::UnrecognisedDdl {
                table,
                expected: REFERENCE_CASCADES,
            });
        }
        let restricted = declared.replace(REFERENCE_CASCADES, REFERENCE_RESTRICTS);
        rewrites.push((*table, restricted, column_names(ctx.tx, table)?));
    }

    ctx.tx.execute_batch("PRAGMA writable_schema = ON;")?;
    let wrote = rewrites.iter().try_for_each(|(table, sql, _)| {
        ctx.tx
            .execute(
                "UPDATE sqlite_master SET sql = ?1 WHERE type = 'table' AND name = ?2",
                rusqlite::params![sql, table],
            )
            .map(|_| ())
    });
    // `RESET` both shuts the door and drops the connection's parsed schema, so the very next statement
    // sees the restricted references instead of the ones this connection read at open.
    ctx.tx.execute_batch("PRAGMA writable_schema = RESET;")?;
    wrote?;

    for (table, _, before) in &rewrites {
        if column_names(ctx.tx, table)? != *before {
            return Err(super::StoreEngineError::UnrecognisedDdl {
                table,
                expected: REFERENCE_CASCADES,
            });
        }
    }
    Ok(())
}

/// The `project_id` declaration a plugin's three settings tables carried up to v23 — a key every row had
/// to hold — and the one v24 leaves them with, where NULL is admissible and means the device layer
/// (`AMB-D-601`). Frozen text, like every step's, and the whole column line rather than the two words that
/// move: `NOT NULL DEFAULT 0` appears on other columns too, and a rewrite has to land on this one alone.
const PROJECT_KEY_REQUIRED: &str = "project_id BIGINT NOT NULL DEFAULT 0 REFERENCES project(id) \
     ON DELETE CASCADE ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED";
/// The same line, opened (`AMB-D-601`). The `DEFAULT 0` goes with the `NOT NULL` it existed for: `0` was
/// the not-yet-written sentinel a deferred reference passes through, and it would now read as a silent
/// dangling key on a table where the absent value is NULL and means something.
const PROJECT_KEY_OPTIONAL: &str = "project_id BIGINT REFERENCES project(id) \
     ON DELETE CASCADE ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED";

/// The three tables v24 opens: everything a plugin's layer decides where to write (`AMB-D-601`).
const LAYERED_TABLES: &[&str] = &["plugin_config", "plugin_secret", "plugin_enable"];

/// v24: let a plugin's gate, settings and secrets be written at the **device** layer (`AMB-D-601`) — the
/// row whose `project_id` is NULL, which a `scope: machine` plugin holds one of for the whole machine.
///
/// **Why this is a declaration rewrite.** Dropping a `NOT NULL` is not something `ALTER TABLE` can do, and
/// the rebuild-and-swap SQLite's documentation prescribes is closed here for the reason
/// [`restrict_the_concept_references`] gives: dropping a table that `project` references performs an
/// implicit `DELETE` that fires the very cascades these tables are built on. So the tables stay where they
/// are and only their stored declaration is rewritten — the same handle v9 and v10 used, on a third clause.
///
/// **Nothing is written to the rows.** Every row already holds a project's id, and every one of them still
/// means what it did: the layer this opens is a place no row stands yet. The device rows' uniqueness comes
/// from the partial indexes in the genesis batch, which a store reaching here already carries — they are
/// legal (and empty) on the `NOT NULL` shape too, which is why they are not this step's to create.
///
/// Read everything before writing anything, and check the column list on the way out, both for the reasons
/// [`restrict_the_concept_references`] states. A table already opened is passed over rather than refused.
fn open_the_plugin_layer_key(ctx: &Ctx<'_>) -> Result<()> {
    let mut rewrites = Vec::new();
    for &table in LAYERED_TABLES {
        if !table_is_here(ctx.tx, table)? {
            continue;
        }
        let declared: String = ctx.tx.query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |r| r.get(0),
        )?;
        if declared.contains(PROJECT_KEY_OPTIONAL) {
            continue;
        }
        if declared.matches(PROJECT_KEY_REQUIRED).count() != 1 {
            return Err(super::StoreEngineError::UnrecognisedDdl {
                table,
                expected: PROJECT_KEY_REQUIRED,
            });
        }
        let opened = declared.replace(PROJECT_KEY_REQUIRED, PROJECT_KEY_OPTIONAL);
        rewrites.push((table, opened, column_names(ctx.tx, table)?));
    }

    ctx.tx.execute_batch("PRAGMA writable_schema = ON;")?;
    let wrote = rewrites.iter().try_for_each(|(table, sql, _)| {
        ctx.tx
            .execute(
                "UPDATE sqlite_master SET sql = ?1 WHERE type = 'table' AND name = ?2",
                rusqlite::params![sql, table],
            )
            .map(|_| ())
    });
    ctx.tx.execute_batch("PRAGMA writable_schema = RESET;")?;
    wrote?;

    for (table, _, before) in &rewrites {
        if column_names(ctx.tx, table)? != *before {
            return Err(super::StoreEngineError::UnrecognisedDdl {
                table,
                expected: PROJECT_KEY_REQUIRED,
            });
        }
    }
    Ok(())
}

/// The shape `binding_project_dir` takes from v25 on — frozen text, like every step's: the registry may
/// rename or reshape the table tomorrow, and what this step built must keep meaning what it meant. Built
/// under a name of its own and renamed into place, which is the whole of the rebuild below.
const BINDINGS_KEYED_BY_ID: &str = "CREATE TABLE binding_project_dir_v25 (\n    \
       id         INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,\n    \
       project_id BIGINT NOT NULL,\n    \
       dir        TEXT NOT NULL,\n    \
       UNIQUE (project_id, dir)\n\
     );";

/// v25: give each bound folder an `id` something else can point at (`AMB-D-648`) — a task says which
/// bound folder it is worked in, and it says so by this id rather than by the path, so moving or renaming
/// the folder leaves the pointer standing.
///
/// **A rebuild, unlike v9/v10/v24.** Those three rewrote a stored declaration in place because the tables
/// they touched are held by `REFERENCES` on both sides, and dropping such a table performs an implicit
/// `DELETE` that fires the very actions being changed. This table is held by none: nothing references it
/// and it references nothing (the folder pointer deliberately outlives the project it names), so
/// SQLite's own rebuild-and-swap is open here — and it is what is needed, since a rowid alias is
/// something no `ALTER TABLE … ADD COLUMN` can add.
///
/// **The pairs come across as they are, and the ids are new.** There is nothing in an upgrading store to
/// read an id off — no build before this one issued any — so the rows are numbered here, in the set's own
/// ascending order, which makes the numbering the same on every machine that upgrades the same index. The
/// pair stays the row's identity as `UNIQUE (project_id, dir)`: the key moves from being the pair to being
/// the id, and what the pair meant — one folder recorded for one project once — is unchanged.
///
/// **Probed, not bare.** A store that never had the table is handed it whole by genesis, `id` included, so
/// it arrives here already keyed and the rebuild would only renumber what is already right. Same shape as
/// [`add_outbox_project`]'s probe, for the same reason.
fn key_the_bindings_by_id(ctx: &Ctx<'_>) -> Result<()> {
    let held: i64 = ctx.tx.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('binding_project_dir') WHERE name = 'id'",
        [],
        |r| r.get(0),
    )?;
    if held > 0 {
        return Ok(());
    }
    ctx.tx.execute_batch(BINDINGS_KEYED_BY_ID)?;
    ctx.tx.execute_batch(
        "INSERT INTO binding_project_dir_v25 (project_id, dir) \
             SELECT project_id, dir FROM binding_project_dir ORDER BY project_id, dir;
         DROP TABLE binding_project_dir;
         ALTER TABLE binding_project_dir_v25 RENAME TO binding_project_dir;",
    )?;
    Ok(())
}

/// The shape `dimension` takes from v30 on — frozen text, like every step's: the registry may rename or
/// reshape the table tomorrow, and what this step built must keep meaning what it meant.
const DIMENSION_WITH_SLUG: &str = "CREATE TABLE dimension (\n    \
       id           INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,\n    \
       project_id   BIGINT NOT NULL DEFAULT 0 REFERENCES project(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,\n    \
       name         TEXT NOT NULL DEFAULT '',\n    \
       notes        TEXT NOT NULL DEFAULT '',\n    \
       cardinality  TEXT NOT NULL DEFAULT '' CHECK(cardinality IN ('', 'single')),\n    \
       ordered      BOOLEAN NOT NULL DEFAULT 0 CHECK(ordered IN (0, 1)),\n    \
       role         TEXT NOT NULL DEFAULT '' CHECK(role IN ('', 'none', 'time_axis')),\n    \
       show_on_card BOOLEAN NOT NULL DEFAULT 0 CHECK(show_on_card IN (0, 1)),\n    \
       required     BOOLEAN NOT NULL DEFAULT 0 CHECK(required IN (0, 1)),\n    \
       order_key    TEXT NOT NULL DEFAULT '',\n    \
       slug         TEXT,\n    \
       created_at   TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),\n    \
       updated_at   TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),\n    \
       UNIQUE (project_id, slug)\n\
     );";

/// The shape `dimension_value` takes from v30 on — frozen text, as above.
const DIMENSION_VALUE_WITH_SLUG: &str = "CREATE TABLE dimension_value (\n    \
       id           INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,\n    \
       dimension_id BIGINT NOT NULL DEFAULT 0 REFERENCES dimension(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,\n    \
       name         TEXT NOT NULL DEFAULT '',\n    \
       order_key    TEXT NOT NULL DEFAULT '',\n    \
       slug         TEXT,\n    \
       start_on     TEXT CHECK(start_on GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),\n    \
       end_on       TEXT CHECK(end_on GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),\n    \
       created_at   TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),\n    \
       updated_at   TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),\n    \
       UNIQUE (dimension_id, slug)\n\
     );";

/// The columns this step carries across, named in full — the copy is by name, not by `SELECT *`, because
/// a store that reached here from an older shape may hold them in another order (two stores at one
/// version legitimately do).
const DIMENSION_COLUMNS: &str = "id, project_id, name, notes, cardinality, ordered, role, \
     show_on_card, required, order_key, created_at, updated_at";
const DIMENSION_VALUE_COLUMNS: &str =
    "id, dimension_id, name, order_key, start_on, end_on, created_at, updated_at";
const TASK_DIMENSION_VALUE_COLUMNS: &str =
    "id, task_id, dimension_id, value_id, created_at, updated_at";

/// v30: give a classification axis and each of its values a **slug** — a readable, stable key that can
/// be spoken outside Amenbo, where a Japanese display name cannot go and `AMB-DIMV-46` can go but says
/// nothing (`AMB-D-735`).
///
/// **A rebuild, because the uniqueness is a table constraint and nothing else reaches every store.** The
/// column alone would be one `ALTER TABLE … ADD COLUMN` per table; what needs the rebuild is
/// `UNIQUE (project_id, slug)` / `UNIQUE (dimension_id, slug)`. SQLite refuses `ADD COLUMN … UNIQUE`, and
/// a `CREATE UNIQUE INDEX` in the genesis batch would run on every open *before* this chain does and
/// break the store it names a column of that is not there yet. A table constraint is the one form both
/// DDL sites emit, so both halves of the population land on the same table — which is the whole reason
/// [`super::schema::Dataset`] grew a constraint slot.
///
/// **The children are emptied first, and that is not an ornament.** `dimension` is referenced by
/// `dimension_value` and `task_dimension_value`, and with foreign keys on, `DROP TABLE` performs an
/// implicit `DELETE` that fires their `RESTRICT` — immediately, and even under
/// `PRAGMA defer_foreign_keys` the violation simply resurfaces at `COMMIT`, since nothing afterwards
/// decrements the counter it left behind. (This is exactly the case v25's note excludes itself from: the
/// table it rebuilt was held by no reference on either side.) So the assignments go to one side, the two
/// parents are rebuilt with no child row pointing at them, and everything comes back in parent order.
/// `task_dimension_value` keeps its own table throughout — only its rows travel — so its index and its
/// declaration are untouched.
///
/// **Backfilled from the id, never from the name.** `crate::slug::base` keeps runs of ASCII
/// alphanumerics, so a Japanese axis name yields one fallback word and every row in this store would
/// come out of the backfill identical. The id is already unique, so `d<id>` / `v<id>` is unique for
/// free, and the leading letter is what a D-Bus name element needs (`AMB-D-733`) and what the door's own
/// shape check demands. Editing one afterwards is `ops::dimension`'s business, not this step's.
///
/// **The retired numbers are carried across.** A record id, once issued, is never reissued
/// (`schema::RECORD_ID`), and the high-water mark that holds that true lives in `sqlite_sequence`, whose
/// row `DROP TABLE` takes with it. Re-inserting the rows would set the mark back to the largest *live*
/// id, handing a deleted axis's number to the next one, so the mark is read before and written after.
///
/// **Probed, not bare.** A store handed its tables whole by today's genesis already has both columns, so
/// it arrives here finished and the rebuild would only churn it. Same shape as [`add_outbox_project`]'s
/// probe, for the same reason.
fn slug_the_dimension_model(ctx: &Ctx<'_>) -> Result<()> {
    let held: i64 = ctx.tx.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('dimension') WHERE name = 'slug'",
        [],
        |r| r.get(0),
    )?;
    if held > 0 {
        return Ok(());
    }

    // The high-water marks, before the drop takes their rows out of `sqlite_sequence`.
    let mut retired: Vec<(&str, i64)> = Vec::new();
    for table in ["dimension", "dimension_value"] {
        let seq: Option<i64> = ctx
            .tx
            .query_row("SELECT seq FROM sqlite_sequence WHERE name = ?1", [table], |r| r.get(0))
            .optional()?;
        if let Some(seq) = seq {
            retired.push((table, seq));
        }
    }

    ctx.tx.execute_batch(&format!(
        "CREATE TABLE dimension_v30 AS SELECT {DIMENSION_COLUMNS} FROM dimension;
         CREATE TABLE dimension_value_v30 AS SELECT {DIMENSION_VALUE_COLUMNS} FROM dimension_value;
         CREATE TABLE task_dimension_value_v30 AS \
             SELECT {TASK_DIMENSION_VALUE_COLUMNS} FROM task_dimension_value;
         DELETE FROM task_dimension_value;
         DROP TABLE dimension_value;
         DROP TABLE dimension;
         {DIMENSION_WITH_SLUG}
         {DIMENSION_VALUE_WITH_SLUG}
         INSERT INTO dimension ({DIMENSION_COLUMNS}, slug) \
             SELECT {DIMENSION_COLUMNS}, 'd' || id FROM dimension_v30;
         INSERT INTO dimension_value ({DIMENSION_VALUE_COLUMNS}, slug) \
             SELECT {DIMENSION_VALUE_COLUMNS}, 'v' || id FROM dimension_value_v30;
         INSERT INTO task_dimension_value ({TASK_DIMENSION_VALUE_COLUMNS}) \
             SELECT {TASK_DIMENSION_VALUE_COLUMNS} FROM task_dimension_value_v30;
         DROP TABLE dimension_v30;
         DROP TABLE dimension_value_v30;
         DROP TABLE task_dimension_value_v30;"
    ))?;

    for (table, seq) in retired {
        // An `UPDATE` alone would miss a table whose rows were all deleted before this ran: it holds a
        // mark and no rows, so re-inserting nothing leaves it with no `sqlite_sequence` row to update.
        let moved = ctx.tx.execute(
            "UPDATE sqlite_sequence SET seq = ?1 WHERE name = ?2 AND seq < ?1",
            rusqlite::params![seq, table],
        )?;
        if moved == 0 {
            ctx.tx.execute(
                "INSERT INTO sqlite_sequence (name, seq) SELECT ?2, ?1 \
                 WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name = ?2)",
                rusqlite::params![seq, table],
            )?;
        }
    }
    Ok(())
}

/// The version a store ends at once the chain has run — the last step's, or the baseline if there is
/// no step. **The chain defines the format version**, so a step cannot be added without the version
/// moving with it, and the version cannot move without a step to carry a store there.
pub const fn latest_version(steps: &[Step]) -> i64 {
    match steps.last() {
        Some(step) => step.to,
        None => BASELINE_VERSION,
    }
}

/// [`latest_version`] of the real chain — what [`crate::model::FORMAT_VERSION`] is.
pub const LATEST_VERSION: i64 = latest_version(STEPS);

/// The steps a store stamped at `from` still has to run. Empty when it is current — and when it is
/// *ahead* of this build, which is not this module's problem to report.
pub fn pending(from: i64, steps: &'static [Step]) -> &'static [Step] {
    let start = steps.partition_point(|s| s.to <= from);
    &steps[start..]
}

/// A chain is well-formed when its steps are strictly increasing and all above the baseline — which is
/// what lets [`pending`] find the resume point by a single partition, and what makes "the version a
/// store carries" name exactly one point in the chain. A malformed chain is a coding defect; the test
/// below holds [`STEPS`] to it.
///
/// The one shape that arrives without anyone writing it is two branches appending a step on the same
/// number, which the second merge leaves side by side. `make schema-renumber` is what moves the
/// trailing steps back into order and freezes the number the last one lands on.
pub fn is_well_formed(steps: &[Step]) -> bool {
    steps.windows(2).all(|w| w[0].to < w[1].to)
        && steps.first().is_none_or(|s| s.to > BASELINE_VERSION)
}

/// What a run of the chain did — for the caller that tells the human (and for the tests).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Run {
    /// The version the store carried when the run started.
    pub from: i64,
    /// The version it carries now. Equals `from` when nothing was pending.
    pub to: i64,
    /// The steps applied, in order.
    pub applied: Vec<&'static str>,
}

impl Run {
    /// Did this run change the store?
    pub fn migrated(&self) -> bool {
        !self.applied.is_empty()
    }
}

/// Run the chain forward over an open store: every pending step, in order, each in its own transaction
/// together with the version stamp that records it.
///
/// A step that fails leaves its own transaction rolled back and the store stamped at the last step that
/// committed — so a re-run resumes there rather than replaying what already landed. (A `Custom` step's
/// file half is outside the transaction and cannot be undone that way: the run as a whole is wrapped in
/// a pre-migration backup.)
///
/// Takes the chain as an argument rather than reading [`STEPS`] so a test can drive a chain of its own.
///
/// `progress` ticks [`Phase::Migrating`] at each step's boundary — a step is one transaction, so that is
/// the finest seam there is, and without it a surface goes silent for the whole chain (the pre-migration
/// backup is the only thing that reports otherwise, and the longer the chain grows the longer the silence).
/// A `Break` from it is **ignored**: a migration is not something to abandon halfway — stopping leaves the
/// store at a version this build cannot open, so a cancel would be a button that only breaks things.
///
/// **The records a step rewrites go on the change feed with it** ([`put_the_rewrites_on_the_feed`]), so
/// they reach the Viewer the way any write's do.
pub fn run(
    engine: &StoreEngine,
    base_dir: &Path,
    steps: &'static [Step],
    progress: &mut impl FnMut(&Progress) -> ControlFlow<()>,
) -> Result<Run> {
    debug_assert!(is_well_formed(steps), "the version chain is not strictly increasing");

    let from = engine.format_version()?;
    let mut run = Run { from, to: from, applied: Vec::new() };

    let todo = pending(from, steps);
    let total = todo.len() as u64;
    for (done, step) in todo.iter().enumerate() {
        let _ = progress(&Progress { phase: Phase::Migrating, done: done as u64, total: Some(total) });
        let tx = engine.transaction()?;
        // Whatever the hook holds from before this `BEGIN` is not this step's to write.
        engine.take_changes();
        match step.apply {
            Apply::Sql(sql) => tx.execute_batch(sql)?,
            Apply::Custom(f) => f(&Ctx { tx: &tx, base_dir })?,
        }
        put_the_rewrites_on_the_feed(engine, &tx)?;
        stamp(&tx, step.to)?;
        tx.commit()?;
        run.to = step.to;
        run.applied.push(step.name);
    }
    // A store born without the incremental vacuum layout is brought over to it here (v152), because this
    // is the one moment the store is held to itself: every other surface is turned away until the chain is
    // done, so the `VACUUM` that does it waits for nobody and nobody waits on it past `busy_timeout`. It
    // runs after the last step has committed, since no transaction may be open around it.
    //
    // **A failure here is not the migration's failure.** The steps have committed and the store is whole
    // at its new version; only its pages stay in the file (a `VACUUM` that cannot finish leaves the file
    // as it was). Rolling the chain back for that would leave a store this build cannot open in exchange
    // for a file that is merely larger, so it is let go. The store stays at its new version, so nothing
    // retries it until a later step makes the chain run again; until then the file keeps its free pages
    // (they are reused by the next writes) and `return_free_pages` does nothing on it.
    if run.migrated() {
        let _ = engine.lay_out_for_incremental_vacuum();
    }
    Ok(run)
}

/// Write the records a step rewrote to the change feed (`AMB-D-1166`), **inside the step's
/// transaction** — the road an operation's commit takes ([`super::write::append_to_change_feed`]), so
/// the Viewer's carrier reads them off the feed and sends those rows and no others. A full re-send no
/// longer comes after an upgrade to carry them: setting the Viewer up again only renews its Worker
/// (`AMB-D-1161`).
///
/// **Only records** ([`super::schema::dataset`]) — the rows a carrier reads back and sends, the ones it
/// withholds left to it as on every other page; this device's own tables are left off. A step declares
/// no project, so each row is written once, with no window, the way a batch that declared none is.
/// Nothing is trimmed here: the next write's commit does that, and a reader whose cursor a long step
/// outruns re-reads the whole store, which is what it would have to do anyway.
///
/// **A store whose feed has no window yet writes nothing**: the row is written with the column v23 adds,
/// and below it there is no such column to write.
fn put_the_rewrites_on_the_feed(engine: &StoreEngine, tx: &Transaction<'_>) -> Result<()> {
    let records: Vec<_> =
        engine.take_changes().into_iter().filter(|c| super::schema::dataset(c.dataset).is_some()).collect();
    if records.is_empty() {
        return Ok(());
    }
    let windowed: i64 = tx.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('change_feed') WHERE name = 'project'",
        [],
        |r| r.get(0),
    )?;
    if windowed == 0 {
        return Ok(());
    }
    super::write::append_to_change_feed(tx, &records, &[None])?;
    Ok(())
}

/// Stamp the store's format version **inside the step's transaction** — the version and the change it
/// describes are one commit. The app version doing the stamping goes with it: it is what a later, older
/// build names when it refuses the store it cannot open.
fn stamp(tx: &Transaction<'_>, version: i64) -> Result<()> {
    for (key, value) in [
        (META_FORMAT_VERSION, version.to_string()),
        (META_FORMAT_VERSION_SET_BY, crate::agent::VERSION.to_string()),
    ] {
        super::engine::upsert_meta(tx, key, Some(&value))?;
    }
    Ok(())
}

/// The three tables v53 lays down or rebuilds under a name of its own, and the four it rebuilds in
/// place — frozen text, like every step's: the registry may reshape them tomorrow, and what this step
/// built must keep meaning what it meant.
const THREE_LAYER_TABLES: &str = r"
CREATE TABLE IF NOT EXISTS automation_placement (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    automation_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    action_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_action(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    order_key TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
CREATE TABLE IF NOT EXISTS automation_placement_note (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    placement_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_placement(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    note_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_note(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    order_key TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
CREATE TABLE IF NOT EXISTS automation_action (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    project_id BIGINT REFERENCES project(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    name TEXT NOT NULL DEFAULT '',
    entry_step_id BIGINT REFERENCES automation_step(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    order_key TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
CREATE TABLE IF NOT EXISTS automation_step (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    action_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_action(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    name TEXT NOT NULL DEFAULT '',
    prompt TEXT NOT NULL DEFAULT '',
    agent TEXT NOT NULL DEFAULT '',
    model TEXT,
    interactive BOOLEAN NOT NULL DEFAULT 0 CHECK(interactive IN (0, 1)),
    work_dir_ref TEXT,
    report_to_task BOOLEAN NOT NULL DEFAULT 0 CHECK(report_to_task IN (0, 1)),
    show_history BOOLEAN NOT NULL DEFAULT 0 CHECK(show_history IN (0, 1)),
    order_key TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
CREATE TABLE IF NOT EXISTS automation_cfg (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    owner_kind TEXT NOT NULL DEFAULT '' CHECK(owner_kind IN ('', 'action', 'placement')),
    owner_id BIGINT NOT NULL DEFAULT 0,
    name TEXT NOT NULL DEFAULT '',
    kind TEXT NOT NULL DEFAULT '' CHECK(kind IN ('', 'taskfilter', 'folder', 'choice', 'number', 'text')),
    required BOOLEAN NOT NULL DEFAULT 0 CHECK(required IN (0, 1)),
    options TEXT,
    value TEXT,
    order_key TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
CREATE TABLE IF NOT EXISTS automation_edge (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    owner_kind TEXT NOT NULL DEFAULT '' CHECK(owner_kind IN ('', 'automation', 'action')),
    owner_id BIGINT NOT NULL DEFAULT 0,
    from_id BIGINT NOT NULL DEFAULT 0,
    exit_name TEXT,
    to_id BIGINT,
    ends TEXT NOT NULL DEFAULT '' CHECK(ends IN ('', 'go', 'done', 'halt')),
    max_times BIGINT,
    order_key TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
CREATE TABLE IF NOT EXISTS automation_wire (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    owner_kind TEXT NOT NULL DEFAULT '' CHECK(owner_kind IN ('', 'automation', 'action')),
    owner_id BIGINT NOT NULL DEFAULT 0,
    from_id BIGINT NOT NULL DEFAULT 0,
    from_exit_name TEXT,
    from_port_name TEXT NOT NULL DEFAULT '',
    to_id BIGINT NOT NULL DEFAULT 0,
    to_port_name TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
";

/// `automation.entry_step_id` as every store from v50 on declares it — frozen text.
const AUTOMATION_ENTRY_STEP: &str = "entry_step_id BIGINT REFERENCES automation_step(id) ON DELETE \
     RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED";
/// The same column pointed at the picture's new boxes.
const AUTOMATION_ENTRY_PLACEMENT: &str = "entry_placement_id BIGINT REFERENCES \
     automation_placement(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED";

/// `automation_run_def` as the registry last declared it, before v166 dropped it — frozen text, like
/// every step's. Genesis handed a store born below v50 this shape, and v53 lays it down now that genesis
/// no longer does.
const RUN_DEF_AS_GENESIS_LAID_IT: &str = r"
CREATE TABLE automation_run_def (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    run_id BIGINT NOT NULL DEFAULT 0 REFERENCES automation_run(id) ON DELETE RESTRICT ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED,
    placement_id BIGINT,
    action_id BIGINT,
    one_at_a_time BOOLEAN NOT NULL DEFAULT 0 CHECK(one_at_a_time IN (0, 1)),
    step_id BIGINT,
    name TEXT NOT NULL DEFAULT '',
    prompt TEXT,
    builtin TEXT,
    builtin_version BIGINT,
    automation_version BIGINT,
    script_program TEXT,
    script_args TEXT NOT NULL DEFAULT '',
    script_timeout_minutes BIGINT,
    agent TEXT NOT NULL DEFAULT '',
    model TEXT,
    interactive BOOLEAN NOT NULL DEFAULT 0 CHECK(interactive IN (0, 1)),
    work_dir_ref TEXT,
    report_to_task BOOLEAN NOT NULL DEFAULT 0 CHECK(report_to_task IN (0, 1)),
    show_history BOOLEAN NOT NULL DEFAULT 0 CHECK(show_history IN (0, 1)),
    show_notes BOOLEAN NOT NULL DEFAULT 0 CHECK(show_notes IN (0, 1)),
    show_decisions BOOLEAN NOT NULL DEFAULT 0 CHECK(show_decisions IN (0, 1)),
    show_comments BOOLEAN NOT NULL DEFAULT 0 CHECK(show_comments IN (0, 1)),
    expected_minutes BIGINT,
    exits TEXT NOT NULL DEFAULT '',
    ins TEXT NOT NULL DEFAULT '',
    cfg TEXT NOT NULL DEFAULT '',
    roles TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT '' CHECK(created_at = '' OR created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'),
    updated_at TEXT NOT NULL DEFAULT '' CHECK(updated_at = '' OR updated_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z')
);
";

/// One step as v52 held it: either it pointed at a library action or it carried its own prompt.
struct StepAtV52 {
    id: i64,
    automation_id: i64,
    name: String,
    action_id: Option<i64>,
    prompt: Option<String>,
    agent: String,
    model: Option<String>,
    interactive: i64,
    work_dir_ref: Option<String>,
    report_to_task: i64,
    show_history: i64,
    order_key: String,
    created_at: String,
    updated_at: String,
}

/// One library action as v52 held it: a prompt, and no steps.
struct ActionAtV52 {
    id: i64,
    project_id: Option<i64>,
    name: String,
    prompt: String,
    order_key: String,
    created_at: String,
    updated_at: String,
}

/// One way out or one port, whichever table it came out of — the two are mirrored the same way.
struct ExitAtV52 {
    id: i64,
    owner_kind: String,
    owner_id: i64,
    name: Option<String>,
    order_key: String,
    created_at: String,
    updated_at: String,
}

struct PortAtV52 {
    id: i64,
    owner_kind: String,
    owner_id: i64,
    direction: String,
    name: String,
    kind: String,
    required: i64,
    order_key: String,
    created_at: String,
    updated_at: String,
}

/// One edge of one automation's picture, drawn between two steps.
struct EdgeAtV52 {
    id: i64,
    automation_id: i64,
    from_step_id: i64,
    exit_name: Option<String>,
    to_step_id: Option<i64>,
    ends: String,
    max_times: Option<i64>,
    order_key: String,
    created_at: String,
    updated_at: String,
}

/// One wire of one automation's picture, drawn between two steps.
struct WireAtV52 {
    id: i64,
    automation_id: i64,
    from_step_id: i64,
    from_exit_name: Option<String>,
    from_port_name: String,
    to_step_id: i64,
    to_port_name: String,
    created_at: String,
    updated_at: String,
}

struct CfgAtV52 {
    id: i64,
    owner_kind: String,
    owner_id: i64,
    name: String,
    kind: String,
    required: i64,
    options: Option<String>,
    value: Option<String>,
    order_key: String,
    created_at: String,
    updated_at: String,
}

/// The counters the new rows are numbered from — max + 1 of what is already there, walked in source-id
/// order so that two machines upgrading the same store land on the same numbers.
struct Minting {
    action: i64,
    step: i64,
    placement: i64,
    exit: i64,
    port: i64,
    cfg: i64,
}

impl Minting {
    fn next(slot: &mut i64) -> i64 {
        let id = *slot;
        *slot += 1;
        id
    }
}

/// v53: fold the automation definition into **three layers** — an automation places actions, an action
/// holds steps, one step is one terminal (`AMB-D-949`).
///
/// At v52 `automation_step` meant two things: a row with a prompt of its own was one terminal, and a row
/// with an `action_id` was a call of a library action. The same word named both on the build screen, and
/// what could be re-used was one terminal's worth. This step gives each word one layer.
///
/// **Every v52 step becomes a placement**, and what it stood for becomes an action:
///
/// - A step that carried its own prompt gives a new library action of its own, in the project the
///   automation is in. The step row stays where it is and becomes that action's one step; what it
///   declared stays on it and is mirrored onto the action, which is what a placement of it is wired by.
/// - A step that pointed at a library action gives a placement of that action. The step row goes: what
///   it carried — the prompt's agent, its model, the three flags — is the action's one step's from here
///   on.
///
/// **Every v52 library action gains one step**, carrying the prompt the action itself used to carry.
///
/// **The one thing this cannot carry across** is two spots running one library action under two
/// different agents. `agent` and `model` are a step's at this version (`AMB-D-950`; v64 moves them
/// onto the placement), and an action has one step here, so the first spot's answer becomes the
/// action's and the second's is not written. An action
/// nothing pointed at gets no agent at all, which the launch check names rather than guesses at.
///
/// **Settings are split in two.** A v52 step declared and answered on one row; an action declared and
/// the step answered on a row of its own. Both become the one shape: the action declares, and the
/// placement answers.
///
/// **Why the tables are rebuilt and `automation` is not.** `automation_step`, `automation_action`,
/// `automation_cfg`, `automation_edge` and `automation_wire` are each either unreferenced or referenced
/// only by rows this step has already taken away, so SQLite's own build-copy-drop-rename is open to
/// them. `automation` is not: `automation_run.automation_id` is `RESTRICT`, and dropping a referenced
/// table performs an implicit `DELETE` that fires it — so for that one table the declaration is
/// rewritten where it stands, v9's procedure met an eighth time. It is one column's `REFERENCES` and its
/// name, never the shape, so the rows are exactly as wide afterwards as before.
///
/// **Skipped whole where there is nothing to fold**: a store born below v50 is handed today's
/// registry by genesis and arrives here already in three layers. What says so is
/// `automation_action.prompt` — the column only the v52 shape has, and the one every read below takes
/// its prompts from. The new tables are no test of it: genesis creates every table a store is
/// *missing* from today's registry, so `automation_placement` is there on a store whose other tables
/// are still v50's. Neither is the presence of `automation_step`, since v50 lays that name down
/// itself ([`name_the_step_after_its_action`] is what clears it away again).
fn fold_the_automation_into_three_layers(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let two_layer: i64 = tx.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('automation_action') WHERE name = 'prompt'",
        [],
        |r| r.get(0),
    )?;
    if two_layer == 0 {
        // Today's registry no longer declares the entry, so a store genesis handed the automation
        // tables arrives without it — and v62 to v131 still read and write it. It is appended as v53
        // declares it, and v132 takes it away again.
        if !column_names(tx, "automation")?.iter().any(|c| c == "entry_placement_id") {
            tx.execute_batch(&format!("ALTER TABLE automation ADD COLUMN {AUTOMATION_ENTRY_PLACEMENT};"))?;
        }
        // Nor does it declare the run's copies, so such a store has them from v50's frozen text — still
        // two-layer, with no placement and a step that names `automation_step`, which v54 drops here
        // rather than renames. Builds before v166 handed it the table from their registry instead, and
        // v62 to v165 are written against that shape. v50 laid the table down in this same chain and
        // nothing has written to it since, so it is taken away and laid down again as those builds laid
        // it; v166 takes it away for good.
        if !column_names(tx, "automation_run_def")?.iter().any(|c| c == "placement_id") {
            tx.execute_batch(&format!("DROP TABLE automation_run_def;\n{RUN_DEF_AS_GENESIS_LAID_IT}"))?;
        }
        return Ok(());
    }

    // ── read the whole definition side before a row moves ──
    let steps: Vec<StepAtV52> = {
        let mut stmt = tx.prepare(
            "SELECT id, automation_id, name, action_id, prompt, agent, model, interactive, \
                    work_dir_ref, report_to_task, show_history, order_key, created_at, updated_at \
             FROM automation_step ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(StepAtV52 {
                id: r.get(0)?,
                automation_id: r.get(1)?,
                name: r.get(2)?,
                action_id: r.get(3)?,
                prompt: r.get(4)?,
                agent: r.get(5)?,
                model: r.get(6)?,
                interactive: r.get(7)?,
                work_dir_ref: r.get(8)?,
                report_to_task: r.get(9)?,
                show_history: r.get(10)?,
                order_key: r.get(11)?,
                created_at: r.get(12)?,
                updated_at: r.get(13)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let actions: Vec<ActionAtV52> = {
        let mut stmt = tx.prepare(
            "SELECT id, project_id, name, prompt, order_key, created_at, updated_at \
             FROM automation_action ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(ActionAtV52 {
                id: r.get(0)?,
                project_id: r.get(1)?,
                name: r.get(2)?,
                prompt: r.get(3)?,
                order_key: r.get(4)?,
                created_at: r.get(5)?,
                updated_at: r.get(6)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let exits: Vec<ExitAtV52> = {
        let mut stmt = tx.prepare(
            "SELECT id, owner_kind, owner_id, name, order_key, created_at, updated_at \
             FROM automation_exit ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(ExitAtV52 {
                id: r.get(0)?,
                owner_kind: r.get(1)?,
                owner_id: r.get(2)?,
                name: r.get(3)?,
                order_key: r.get(4)?,
                created_at: r.get(5)?,
                updated_at: r.get(6)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let ports: Vec<PortAtV52> = {
        let mut stmt = tx.prepare(
            "SELECT id, owner_kind, owner_id, direction, name, kind, required, order_key, \
                    created_at, updated_at FROM automation_port ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(PortAtV52 {
                id: r.get(0)?,
                owner_kind: r.get(1)?,
                owner_id: r.get(2)?,
                direction: r.get(3)?,
                name: r.get(4)?,
                kind: r.get(5)?,
                required: r.get(6)?,
                order_key: r.get(7)?,
                created_at: r.get(8)?,
                updated_at: r.get(9)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let cfgs: Vec<CfgAtV52> = {
        let mut stmt = tx.prepare(
            "SELECT id, owner_kind, owner_id, name, kind, required, options, value, order_key, \
                    created_at, updated_at FROM automation_cfg ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(CfgAtV52 {
                id: r.get(0)?,
                owner_kind: r.get(1)?,
                owner_id: r.get(2)?,
                name: r.get(3)?,
                kind: r.get(4)?,
                required: r.get(5)?,
                options: r.get(6)?,
                value: r.get(7)?,
                order_key: r.get(8)?,
                created_at: r.get(9)?,
                updated_at: r.get(10)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let edges: Vec<EdgeAtV52> = {
        let mut stmt = tx.prepare(
            "SELECT id, automation_id, from_step_id, exit_name, to_step_id, ends, max_times, \
                    order_key, created_at, updated_at FROM automation_edge ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(EdgeAtV52 {
                id: r.get(0)?,
                automation_id: r.get(1)?,
                from_step_id: r.get(2)?,
                exit_name: r.get(3)?,
                to_step_id: r.get(4)?,
                ends: r.get(5)?,
                max_times: r.get(6)?,
                order_key: r.get(7)?,
                created_at: r.get(8)?,
                updated_at: r.get(9)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let wires: Vec<WireAtV52> = {
        let mut stmt = tx.prepare(
            "SELECT id, automation_id, from_step_id, from_exit_name, from_port_name, to_step_id, \
                    to_port_name, created_at, updated_at FROM automation_wire ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(WireAtV52 {
                id: r.get(0)?,
                automation_id: r.get(1)?,
                from_step_id: r.get(2)?,
                from_exit_name: r.get(3)?,
                from_port_name: r.get(4)?,
                to_step_id: r.get(5)?,
                to_port_name: r.get(6)?,
                created_at: r.get(7)?,
                updated_at: r.get(8)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let step_notes: Vec<(i64, i64, i64, String, String, String)> = {
        let mut stmt = tx.prepare(
            "SELECT id, step_id, note_id, order_key, created_at, updated_at \
             FROM automation_step_note ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let run_defs: Vec<(i64, Option<i64>)> = {
        let mut stmt =
            tx.prepare("SELECT id, step_id FROM automation_run_def ORDER BY id")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    // Which project each automation is in — the shelf a new action made from one of its steps lands on.
    let in_project: BTreeMap<i64, i64> = {
        let mut stmt = tx.prepare("SELECT id, project_id FROM automation ORDER BY id")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
        rows.collect::<rusqlite::Result<BTreeMap<_, _>>>()?
    };
    let entries: Vec<(i64, Option<i64>)> = {
        let mut stmt = tx.prepare("SELECT id, entry_step_id FROM automation ORDER BY id")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };

    let mut mint = Minting {
        action: actions.iter().map(|a| a.id).max().unwrap_or(0) + 1,
        step: steps.iter().map(|s| s.id).max().unwrap_or(0) + 1,
        placement: 1,
        exit: exits.iter().map(|e| e.id).max().unwrap_or(0) + 1,
        port: ports.iter().map(|p| p.id).max().unwrap_or(0) + 1,
        cfg: cfgs.iter().map(|c| c.id).max().unwrap_or(0) + 1,
    };

    // ── take the old rows out of the way, then lay the new tables down ──
    tx.execute_batch(
        "UPDATE automation SET entry_step_id = NULL;
         DELETE FROM automation_step_note;
         DELETE FROM automation_edge;
         DELETE FROM automation_wire;
         DELETE FROM automation_cfg;
         DELETE FROM automation_step;
         DROP TABLE automation_step_note;
         DROP TABLE automation_edge;
         DROP TABLE automation_wire;
         DROP TABLE automation_cfg;
         DROP TABLE automation_step;
         DROP TABLE automation_action;",
    )?;
    tx.execute_batch(THREE_LAYER_TABLES)?;
    // `automation_run_def` is the one table here that is neither rebuilt nor dropped — the run half
    // stands where it is — so the column is appended, and only where the store does not already carry
    // it (a store whose run table a build before v166 created from its registry does).
    let carries_placement: i64 = tx.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('automation_run_def') WHERE name = 'placement_id'",
        [],
        |r| r.get(0),
    )?;
    if carries_placement == 0 {
        tx.execute_batch(
            "ALTER TABLE automation_run_def ADD COLUMN placement_id BIGINT \
                 REFERENCES automation_placement(id) \
                 ON DELETE SET NULL ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED;",
        )?;
    }
    point_the_entry_at_a_placement(ctx)?;

    // ── the library: every action keeps its row and gains the one step its prompt becomes ──
    let mut inner_step: BTreeMap<i64, i64> = BTreeMap::new();
    for action in &actions {
        let carried = steps.iter().find(|s| s.action_id == Some(action.id));
        let step_id = Minting::next(&mut mint.step);
        tx.execute(
            "INSERT INTO automation_step (id, action_id, name, prompt, agent, model, interactive, \
                 work_dir_ref, report_to_task, show_history, order_key, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            rusqlite::params![
                step_id,
                action.id,
                action.name,
                action.prompt,
                carried.map(|s| s.agent.as_str()).unwrap_or(""),
                carried.and_then(|s| s.model.as_deref()),
                carried.map(|s| s.interactive).unwrap_or(0),
                carried.and_then(|s| s.work_dir_ref.as_deref()),
                carried.map(|s| s.report_to_task).unwrap_or(0),
                carried.map(|s| s.show_history).unwrap_or(1),
                "a0",
                action.created_at,
                action.updated_at,
            ],
        )?;
        tx.execute(
            "INSERT INTO automation_action (id, project_id, name, entry_step_id, order_key, \
                 created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                action.id,
                action.project_id,
                action.name,
                step_id,
                action.order_key,
                action.created_at,
                action.updated_at,
            ],
        )?;
        mirror_declarations(tx, &mut mint, &exits, &ports, ("action", action.id), ("step", step_id))?;
        inner_step.insert(action.id, step_id);
    }

    // ── every v52 step becomes a placement, and an action of its own where it carried a prompt ──
    let mut placement_of: BTreeMap<i64, i64> = BTreeMap::new();
    let mut step_now: BTreeMap<i64, i64> = BTreeMap::new();
    let mut kept_steps: BTreeSet<i64> = inner_step.values().copied().collect();
    let mut action_of_step: BTreeMap<i64, i64> = BTreeMap::new();
    for step in &steps {
        let action_id = match step.action_id {
            Some(action_id) => {
                step_now.insert(step.id, *inner_step.get(&action_id).unwrap_or(&0));
                action_id
            }
            None => {
                let action_id = Minting::next(&mut mint.action);
                tx.execute(
                    "INSERT INTO automation_action (id, project_id, name, entry_step_id, order_key, \
                         created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    rusqlite::params![
                        action_id,
                        in_project.get(&step.automation_id),
                        step.name,
                        step.id,
                        step.order_key,
                        step.created_at,
                        step.updated_at,
                    ],
                )?;
                tx.execute(
                    "INSERT INTO automation_step (id, action_id, name, prompt, agent, model, \
                         interactive, work_dir_ref, report_to_task, show_history, order_key, \
                         created_at, updated_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                    rusqlite::params![
                        step.id,
                        action_id,
                        step.name,
                        step.prompt.clone().unwrap_or_default(),
                        step.agent,
                        step.model,
                        step.interactive,
                        step.work_dir_ref,
                        step.report_to_task,
                        step.show_history,
                        "a0",
                        step.created_at,
                        step.updated_at,
                    ],
                )?;
                mirror_declarations(
                    tx,
                    &mut mint,
                    &exits,
                    &ports,
                    ("step", step.id),
                    ("action", action_id),
                )?;
                kept_steps.insert(step.id);
                step_now.insert(step.id, step.id);
                action_id
            }
        };
        let placement_id = Minting::next(&mut mint.placement);
        tx.execute(
            "INSERT INTO automation_placement (id, automation_id, action_id, order_key, created_at, \
                 updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![
                placement_id,
                step.automation_id,
                action_id,
                step.order_key,
                step.created_at,
                step.updated_at,
            ],
        )?;
        placement_of.insert(step.id, placement_id);
        action_of_step.insert(step.id, action_id);
    }

    // ── the ways out and ports of a step that is gone go with it ──
    for exit in &exits {
        if exit.owner_kind == "step" && !kept_steps.contains(&exit.owner_id) {
            tx.execute(
                "DELETE FROM automation_port WHERE owner_kind = 'exit' AND owner_id = ?1",
                [exit.id],
            )?;
            tx.execute("DELETE FROM automation_exit WHERE id = ?1", [exit.id])?;
        }
    }
    for port in &ports {
        if port.owner_kind == "step" && !kept_steps.contains(&port.owner_id) {
            tx.execute("DELETE FROM automation_port WHERE id = ?1", [port.id])?;
        }
    }

    // ── settings: the action declares, the placement answers ──
    for cfg in &cfgs {
        if cfg.owner_kind == "action" {
            write_cfg(tx, cfg, cfg.id, "action", cfg.owner_id, None)?;
            continue;
        }
        let Some(&placement_id) = placement_of.get(&cfg.owner_id) else { continue };
        let carried_its_own = steps
            .iter()
            .find(|s| s.id == cfg.owner_id)
            .is_some_and(|s| s.action_id.is_none());
        if carried_its_own {
            // One row was both halves. The declaration goes onto the action the step became, and the
            // answer — where there is one — onto the placement of it.
            let action_id = *action_of_step.get(&cfg.owner_id).unwrap_or(&0);
            write_cfg(tx, cfg, cfg.id, "action", action_id, None)?;
            if cfg.value.is_some() {
                let id = Minting::next(&mut mint.cfg);
                write_cfg(tx, cfg, id, "placement", placement_id, cfg.value.as_deref())?;
            }
        } else {
            write_cfg(tx, cfg, cfg.id, "placement", placement_id, cfg.value.as_deref())?;
        }
    }

    // ── the picture: the same lines, between placements now ──
    for edge in &edges {
        let Some(&from_id) = placement_of.get(&edge.from_step_id) else { continue };
        let to_id = match edge.to_step_id {
            Some(to_step) => match placement_of.get(&to_step) {
                Some(&to_id) => Some(to_id),
                // The step it went on to did not become a placement, so the line decides nothing.
                None => continue,
            },
            None => None,
        };
        tx.execute(
            "INSERT INTO automation_edge (id, owner_kind, owner_id, from_id, exit_name, to_id, ends, \
                 max_times, order_key, created_at, updated_at) \
             VALUES (?1, 'automation', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            rusqlite::params![
                edge.id,
                edge.automation_id,
                from_id,
                edge.exit_name,
                to_id,
                edge.ends,
                edge.max_times,
                edge.order_key,
                edge.created_at,
                edge.updated_at,
            ],
        )?;
    }
    for wire in &wires {
        let (Some(&from_id), Some(&to_id)) =
            (placement_of.get(&wire.from_step_id), placement_of.get(&wire.to_step_id))
        else {
            continue;
        };
        tx.execute(
            "INSERT INTO automation_wire (id, owner_kind, owner_id, from_id, from_exit_name, \
                 from_port_name, to_id, to_port_name, created_at, updated_at) \
             VALUES (?1, 'automation', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![
                wire.id,
                wire.automation_id,
                from_id,
                wire.from_exit_name,
                wire.from_port_name,
                to_id,
                wire.to_port_name,
                wire.created_at,
                wire.updated_at,
            ],
        )?;
    }
    for (id, step_id, note_id, order_key, created, updated) in &step_notes {
        let Some(&placement_id) = placement_of.get(step_id) else { continue };
        tx.execute(
            "INSERT INTO automation_placement_note (id, placement_id, note_id, order_key, \
                 created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![id, placement_id, note_id, order_key, created, updated],
        )?;
    }

    // ── what the entry and the runs point at ──
    for (automation_id, entry_step) in &entries {
        let Some(entry_step) = entry_step else { continue };
        let Some(&placement_id) = placement_of.get(entry_step) else { continue };
        tx.execute(
            "UPDATE automation SET entry_placement_id = ?1 WHERE id = ?2",
            rusqlite::params![placement_id, automation_id],
        )?;
    }
    for (def_id, step_id) in &run_defs {
        let Some(step_id) = step_id else { continue };
        tx.execute(
            "UPDATE automation_run_def SET placement_id = ?1, step_id = ?2 WHERE id = ?3",
            rusqlite::params![
                placement_of.get(step_id),
                step_now.get(step_id),
                def_id,
            ],
        )?;
    }
    Ok(())
}

/// Write one `automation_cfg` row, taking everything but the owner and the answer from the v52 row it
/// came out of.
fn write_cfg(
    tx: &Transaction<'_>,
    from: &CfgAtV52,
    id: i64,
    owner_kind: &str,
    owner_id: i64,
    value: Option<&str>,
) -> Result<()> {
    tx.execute(
        "INSERT INTO automation_cfg (id, owner_kind, owner_id, name, kind, required, options, \
             value, order_key, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        rusqlite::params![
            id,
            owner_kind,
            owner_id,
            from.name,
            from.kind,
            from.required,
            from.options,
            value,
            from.order_key,
            from.created_at,
            from.updated_at,
        ],
    )?;
    Ok(())
}

/// **Copy one owner's ways out and inputs onto another**, with the outputs hanging on each way out.
///
/// An action of one step declares the same names twice over: on the action, which is what a placement of
/// it is wired by, and on the step, which is what the picture inside it is drawn with. The copy is what
/// makes an action of one step behave exactly as the step it was folded out of did; what joins the two
/// copies is drawn a step later, by [`join_the_action_to_its_step`], off the names this one left
/// matching.
fn mirror_declarations(
    tx: &Transaction<'_>,
    mint: &mut Minting,
    exits: &[ExitAtV52],
    ports: &[PortAtV52],
    from: (&str, i64),
    to: (&str, i64),
) -> Result<()> {
    for exit in exits.iter().filter(|e| e.owner_kind == from.0 && e.owner_id == from.1) {
        let exit_id = Minting::next(&mut mint.exit);
        tx.execute(
            "INSERT INTO automation_exit (id, owner_kind, owner_id, name, order_key, created_at, \
                 updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                exit_id,
                to.0,
                to.1,
                exit.name,
                exit.order_key,
                exit.created_at,
                exit.updated_at,
            ],
        )?;
        for port in ports
            .iter()
            .filter(|p| p.owner_kind == "exit" && p.owner_id == exit.id && p.direction == "out")
        {
            let port_id = Minting::next(&mut mint.port);
            tx.execute(
                "INSERT INTO automation_port (id, owner_kind, owner_id, direction, name, kind, \
                     required, order_key, created_at, updated_at) \
                 VALUES (?1, 'exit', ?2, 'out', ?3, ?4, ?5, ?6, ?7, ?8)",
                rusqlite::params![
                    port_id,
                    exit_id,
                    port.name,
                    port.kind,
                    port.required,
                    port.order_key,
                    port.created_at,
                    port.updated_at,
                ],
            )?;
        }
    }
    for port in ports
        .iter()
        .filter(|p| p.owner_kind == from.0 && p.owner_id == from.1 && p.direction == "in")
    {
        let port_id = Minting::next(&mut mint.port);
        tx.execute(
            "INSERT INTO automation_port (id, owner_kind, owner_id, direction, name, kind, \
                 required, order_key, created_at, updated_at) \
             VALUES (?1, ?2, ?3, 'in', ?4, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![
                port_id,
                to.0,
                to.1,
                port.name,
                port.kind,
                port.required,
                port.order_key,
                port.created_at,
                port.updated_at,
            ],
        )?;
    }
    Ok(())
}

/// v55: an action's declarations are **joined** to the step inside it (`AMB-T-5311`).
///
/// v53 left an action of one step declaring the same names twice over — on the action, which is what a
/// placement of it is wired by, and on the step, which is what the picture inside it is drawn with
/// ([`mirror_declarations`]). Carrying the same name is not a join: nothing said that leaving the step
/// leaves the action, and nothing said that what the action is handed reaches the step. A run walking
/// into such an action would reach its one step and find no way out of the action at all.
///
/// Three things happen here, in this order:
///
/// 1. **`automation_edge` gains `exit_to`** — the way out of the action an `Exit` edge returns to. A
///    plain `ALTER TABLE … ADD COLUMN`: it is nullable, so every row already there reads as saying
///    nothing, which is what they mean.
/// 2. **`ends` admits `'exit'`.** v9's procedure met a ninth time, copied rather than called, for the
///    reasons [`admit_rejected_task_status`] gives at length — the set is widened in place because four
///    tables reference this picture's neighbours and the rebuild SQLite prescribes is shut. Nothing is
///    written to the rows: no row can be carrying a value the column never accepted.
/// 3. **The lines are drawn.** For every action holding exactly one step — which is every action v53
///    made — each of the step's ways out is given an `Exit` edge onto the action's way out of the same
///    name, and each input the action declares is wired from the boundary (`0`) onto the step's input of
///    the same name. The name is what the mirror left behind, so it is what the join is read off; from
///    here on the line is the truth and the names may part.
///
/// **Only where nothing is drawn yet.** A way out that already says what happens after it is left
/// alone, and so is a wire already drawn between the same two ends — a store stamped back and run
/// forward again lands on what it had, rather than a second copy of it.
///
/// An action with two steps or more is skipped whole: which of them leaves by which way out is a
/// picture only its author can draw, and guessing it would draw a wrong one that looks deliberate.
///
/// **The third line came later.** What the step hands *on* is wired out to the action by
/// [`wire_the_step_s_outputs_out_to_the_action`] (v58) — this step drew the other two only, which left
/// a run leaving such an action carrying nothing.
fn join_the_action_to_its_step(ctx: &Ctx<'_>) -> Result<()> {
    /// The closed set as every store from v50 on declares it — frozen text, like every step's.
    const NARROW: &str = "CHECK(ends IN ('', 'go', 'done', 'halt'))";
    /// The same set with the way out of an action a picture inside it returns to.
    const WIDE: &str = "CHECK(ends IN ('', 'go', 'done', 'halt', 'exit'))";

    let tx = ctx.tx;
    let has_column: i64 = tx.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('automation_edge') WHERE name = 'exit_to'",
        [],
        |r| r.get(0),
    )?;
    if has_column == 0 {
        tx.execute_batch("ALTER TABLE automation_edge ADD COLUMN exit_to TEXT;")?;
    }

    let declared: String = tx.query_row(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'automation_edge'",
        [],
        |r| r.get(0),
    )?;
    if !declared.contains(WIDE) {
        if !declared.contains(NARROW) {
            return Err(super::StoreEngineError::UnrecognisedDdl {
                table: "automation_edge",
                expected: NARROW,
            });
        }
        let widened = declared.replace(NARROW, WIDE);
        let before = column_names(tx, "automation_edge")?;
        tx.execute_batch("PRAGMA writable_schema = ON;")?;
        let wrote = tx.execute(
            "UPDATE sqlite_master SET sql = ?1 WHERE type = 'table' AND name = 'automation_edge'",
            [&widened],
        );
        // `RESET` both shuts the door and drops the connection's parsed schema, so the very next
        // statement sees the widened `CHECK` instead of the one this connection read at open.
        tx.execute_batch("PRAGMA writable_schema = RESET;")?;
        wrote?;
        let after = column_names(tx, "automation_edge")?;
        if before != after {
            return Err(super::StoreEngineError::UnrecognisedDdl {
                table: "automation_edge",
                expected: NARROW,
            });
        }
    }

    // ── the lines ──
    let lone_steps: Vec<(i64, i64)> = {
        let mut stmt = tx.prepare(
            "SELECT action_id, MIN(id) FROM automation_action_step GROUP BY action_id \
             HAVING COUNT(*) = 1",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    if lone_steps.is_empty() {
        return Ok(());
    }
    let mut edge_id: i64 =
        tx.query_row("SELECT COALESCE(MAX(id), 0) + 1 FROM automation_edge", [], |r| r.get(0))?;
    let mut wire_id: i64 =
        tx.query_row("SELECT COALESCE(MAX(id), 0) + 1 FROM automation_wire", [], |r| r.get(0))?;
    let now = crate::time::Timestamp::now().to_rfc3339_z();

    for (action_id, step_id) in lone_steps {
        let mut last_key: Option<String> = tx.query_row(
            "SELECT MAX(order_key) FROM automation_edge WHERE owner_kind = 'action' AND owner_id = ?1",
            [action_id],
            |r| r.get(0),
        )?;
        let shared_exits: Vec<Option<String>> = {
            let mut stmt = tx.prepare(
                "SELECT s.name FROM automation_exit s \
                 WHERE s.owner_kind = 'step' AND s.owner_id = ?1 \
                   AND EXISTS (SELECT 1 FROM automation_exit a \
                               WHERE a.owner_kind = 'action' AND a.owner_id = ?2 \
                                 AND a.name IS s.name) \
                   AND NOT EXISTS (SELECT 1 FROM automation_edge e \
                                   WHERE e.owner_kind = 'action' AND e.from_id = ?1 \
                                     AND e.exit_name IS s.name) \
                 ORDER BY s.order_key, s.id",
            )?;
            let rows = stmt.query_map(rusqlite::params![step_id, action_id], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for name in shared_exits {
            let order_key = crate::order::legacy::key_between(last_key.as_deref(), None);
            tx.execute(
                "INSERT INTO automation_edge (id, owner_kind, owner_id, from_id, exit_name, to_id, \
                     ends, exit_to, max_times, order_key, created_at, updated_at) \
                 VALUES (?1, 'action', ?2, ?3, ?4, NULL, 'exit', ?4, NULL, ?5, ?6, ?6)",
                rusqlite::params![edge_id, action_id, step_id, name, order_key, now],
            )?;
            edge_id += 1;
            last_key = Some(order_key);
        }
        let shared_inputs: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT a.name FROM automation_port a \
                 WHERE a.owner_kind = 'action' AND a.owner_id = ?1 AND a.direction = 'in' \
                   AND EXISTS (SELECT 1 FROM automation_port s \
                               WHERE s.owner_kind = 'step' AND s.owner_id = ?2 \
                                 AND s.direction = 'in' AND s.name = a.name) \
                   AND NOT EXISTS (SELECT 1 FROM automation_wire w \
                                   WHERE w.owner_kind = 'action' AND w.owner_id = ?1 \
                                     AND w.from_id = 0 AND w.from_port_name = a.name \
                                     AND w.to_id = ?2 AND w.to_port_name = a.name) \
                 ORDER BY a.order_key, a.id",
            )?;
            let rows = stmt.query_map(rusqlite::params![action_id, step_id], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for name in shared_inputs {
            tx.execute(
                "INSERT INTO automation_wire (id, owner_kind, owner_id, from_id, from_exit_name, \
                     from_port_name, to_id, to_port_name, created_at, updated_at) \
                 VALUES (?1, 'action', ?2, 0, NULL, ?3, ?4, ?3, ?5, ?5)",
                rusqlite::params![wire_id, action_id, name, step_id, now],
            )?;
            wire_id += 1;
        }
    }
    Ok(())
}

/// v58: what a lone step hands on is **wired out to the action** around it (`AMB-T-5341`).
///
/// [`join_the_action_to_its_step`] drew two of the three lines an action of one step needs: the way out
/// of the step returns to the way out of the action, and what the action takes in reaches the step.
/// What the step hands *on* was left where it was. So a run walking such an action reached the step,
/// took its way out, and arrived at the next placement with nothing to fill its inputs with — and where
/// one of those was required, the run stopped there ([`crate::ops::automation_step`]).
///
/// The line runs from the step's way out into the boundary (`0` — [`crate::model::ACTION_BOUNDARY`]),
/// which is where a placement of the action is read from. What is joined is what the mirror left
/// behind: an output on a way out of the step is wired out where the action carries a way out of the
/// same name with an output of the same name on it. From here the line is the truth and the names may
/// part, exactly as v55 says of the other two.
///
/// **An action of two steps or more is skipped whole**, for v55's reason: which of them hands the
/// action's output on is a picture only its author can draw.
///
/// **Only where nothing is drawn yet.** A wire already joining those same two ends is left alone, so a
/// store stamped back and run forward again lands on what it had rather than a second copy of it.
///
/// **No shape moves here** — the step writes rows and no DDL — so this version's frozen file
/// (`super::schema_frozen`, test-only) is byte-identical to v57's, the way v6's is to v5's.
fn wire_the_step_s_outputs_out_to_the_action(ctx: &Ctx<'_>) -> Result<()> {
    let tx = ctx.tx;
    let lone_steps: Vec<(i64, i64)> = {
        let mut stmt = tx.prepare(
            "SELECT action_id, MIN(id) FROM automation_action_step GROUP BY action_id \
             HAVING COUNT(*) = 1",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    if lone_steps.is_empty() {
        return Ok(());
    }
    let mut wire_id: i64 =
        tx.query_row("SELECT COALESCE(MAX(id), 0) + 1 FROM automation_wire", [], |r| r.get(0))?;
    let now = crate::time::Timestamp::now().to_rfc3339_z();

    for (action_id, step_id) in lone_steps {
        // An `out` hangs on the way out rather than on the step, so both halves of the match are a
        // pair: the way out's name and the port's. `IS` is what compares the unnamed way out, whose
        // name is NULL on both sides.
        let shared_outputs: Vec<(Option<String>, String)> = {
            let mut stmt = tx.prepare(
                "SELECT se.name, sp.name FROM automation_exit se \
                 JOIN automation_port sp \
                   ON sp.owner_kind = 'exit' AND sp.owner_id = se.id AND sp.direction = 'out' \
                 WHERE se.owner_kind = 'step' AND se.owner_id = ?1 \
                   AND EXISTS (SELECT 1 FROM automation_exit ae \
                               JOIN automation_port ap \
                                 ON ap.owner_kind = 'exit' AND ap.owner_id = ae.id \
                                    AND ap.direction = 'out' \
                               WHERE ae.owner_kind = 'action' AND ae.owner_id = ?2 \
                                 AND ae.name IS se.name AND ap.name = sp.name) \
                   AND NOT EXISTS (SELECT 1 FROM automation_wire w \
                                   WHERE w.owner_kind = 'action' AND w.owner_id = ?2 \
                                     AND w.from_id = ?1 AND w.from_exit_name IS se.name \
                                     AND w.from_port_name = sp.name \
                                     AND w.to_id = 0 AND w.to_port_name = sp.name) \
                 ORDER BY se.order_key, se.id, sp.order_key, sp.id",
            )?;
            let rows = stmt.query_map(rusqlite::params![step_id, action_id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (exit_name, port_name) in shared_outputs {
            tx.execute(
                "INSERT INTO automation_wire (id, owner_kind, owner_id, from_id, from_exit_name, \
                     from_port_name, to_id, to_port_name, created_at, updated_at) \
                 VALUES (?1, 'action', ?2, ?3, ?4, ?5, 0, ?5, ?6, ?6)",
                rusqlite::params![wire_id, action_id, step_id, exit_name, port_name, now],
            )?;
            wire_id += 1;
        }
    }
    Ok(())
}

/// Rewrite `automation`'s entry column where it stands: a new name and a new table to point at, and not
/// one column more or fewer. v9's procedure, and its reasons — the table is referenced by
/// `automation_run` with `RESTRICT`, so the build-copy-drop-rename SQLite prescribes would take every
/// run of it, and `PRAGMA foreign_keys = OFF` is a no-op inside the transaction a step is.
///
/// Checked both ways round it: the declaration must carry the clause this step knows, and the column
/// count must be the same afterwards. `writable_schema` is shut before anything else can fail, since it
/// is connection state that would outlive this step's rolled-back transaction.
fn point_the_entry_at_a_placement(ctx: &Ctx<'_>) -> Result<()> {
    let declared: String = ctx.tx.query_row(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'automation'",
        [],
        |r| r.get(0),
    )?;
    if declared.contains("entry_placement_id") {
        return Ok(());
    }
    if !declared.contains(AUTOMATION_ENTRY_STEP) {
        return Err(super::StoreEngineError::UnrecognisedDdl {
            table: "automation",
            expected: AUTOMATION_ENTRY_STEP,
        });
    }
    let pointed = declared.replace(AUTOMATION_ENTRY_STEP, AUTOMATION_ENTRY_PLACEMENT);

    let before = column_names(ctx.tx, "automation")?.len();
    ctx.tx.execute_batch("PRAGMA writable_schema = ON;")?;
    let wrote = ctx.tx.execute(
        "UPDATE sqlite_master SET sql = ?1 WHERE type = 'table' AND name = 'automation'",
        [&pointed],
    );
    ctx.tx.execute_batch("PRAGMA writable_schema = RESET;")?;
    wrote?;
    let after = column_names(ctx.tx, "automation")?;
    if after.len() != before || !after.iter().any(|c| c == "entry_placement_id") {
        return Err(super::StoreEngineError::UnrecognisedDdl {
            table: "automation",
            expected: AUTOMATION_ENTRY_STEP,
        });
    }
    Ok(())
}

/// v54: `automation_step` becomes `automation_action_step` — the table takes the name of the owner
/// v53 moved it to (`AMB-D-949`).
///
/// Every table here whose rows hang off one other table is spelled `<owner>_<thing>`:
/// `task_comment`, `task_commit`, `decision_comment`, `project_notify_target`. A step hung on an
/// automation until v53 and hangs on an action from v53 on, so the name owed one word more.
/// `automation_action` keeps the spelling it has: an action is a project's or the device's, and its
/// `automation_` is the feature it belongs to rather than an owner.
///
/// **The genesis table is dropped before the rename, for the reason [`rename_the_outbox`] gives.**
/// Genesis is `CREATE TABLE IF NOT EXISTS` over today's registry and runs before this chain on
/// every open, so a store arriving here already carries an empty `automation_action_step` and
/// `ALTER TABLE … RENAME TO` would fail on a name already taken. Dropping it leaves the rename a
/// rename: the rows and the ids stay exactly what they were, and nothing references the empty one
/// — what `automation_action.entry_step_id` and `automation_run_def.step_id` name is still the old
/// name at this point, which is also what SQLite rewrites for us as the rename lands.
///
/// **Two shapes answer to the old name, and only one of them is carried.** A store that reached v53
/// with steps in it holds the three-layer table, which is this one under its old name. A store born
/// below v50 holds something else: [`lay_the_automation_tables_down`] writes the two-layer table out
/// in frozen text, so from here on it lays down a name today's registry no longer has, on a store
/// genesis has already handed the right one to. That table is a leftover — no op runs during a
/// migration, so nothing has ever written a row into it — and what it owes is to go, not to be
/// carried over the table genesis built. `automation_id` is what tells them apart: the column only
/// the two-layer shape has.
///
/// **The feed is rewritten with it**, the way v33 rewrote `dependency`. `change_feed.dataset` is
/// the key a carrier reads off the ledger and hands back to `sync records`, which answers only to
/// the datasets the registry declares — so a row still saying `automation_step` would be refused
/// rather than served. Frozen text, like every step's: the registry may rename the table again
/// tomorrow, and what this step rewrote must keep meaning what it meant.
fn name_the_step_after_its_action(ctx: &Ctx<'_>) -> Result<()> {
    if table_is_here(ctx.tx, "automation_step")? {
        let leftover: i64 = ctx.tx.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('automation_step') WHERE name = 'automation_id'",
            [],
            |r| r.get(0),
        )?;
        if leftover > 0 {
            ctx.tx.execute_batch("DROP TABLE automation_step;")?;
        } else {
            ctx.tx.execute_batch(
                "DROP TABLE IF EXISTS automation_action_step;
                 ALTER TABLE automation_step RENAME TO automation_action_step;",
            )?;
        }
    }
    ctx.tx.execute_batch(
        "UPDATE change_feed SET dataset = 'automation_action_step' \
             WHERE dataset = 'automation_step';",
    )?;
    Ok(())
}

/// v57: `automation.preamble` goes (`AMB-D-952`).
///
/// What a step is told before its own prompt says how a run works, not what this automation does, so
/// it reads the same on every automation there is. It is written in the build from here on
/// ([`crate::agents::preamble`]) and composed into each launch from there, which leaves the column
/// written by nobody and read by nobody — and a column in that state is one every later reader has to
/// work out again. It goes with the reason for it.
///
/// **Nothing is carried across.** What a row holds is either the standing text a build put there or a
/// sentence somebody typed over it, and neither has anywhere to go: no launch looks at the row again.
/// A store's own history is what the pre-migration backup keeps.
///
/// **Dropped where it stands.** The column is plain text with no index, no key and no `CHECK` naming
/// it, which is the case SQLite's own `DROP COLUMN` takes. Rebuilding the table is not open to this
/// step anyway — `automation_run` and `automation_placement` both reference `automation`, and v30's
/// note says what a `DROP TABLE` does to a `RESTRICT` that points at it.
///
/// **Probed, not bare.** A store born from today's registry never had the column: genesis creates a
/// table it is missing whole, from a registry this change has already taken it out of. Such a store
/// arrives here finished, and a bare `ALTER TABLE` would fail on it rather than pass over it.
fn take_the_preamble_off_the_definition(ctx: &Ctx<'_>) -> Result<()> {
    let held: i64 = ctx.tx.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('automation') WHERE name = 'preamble'",
        [],
        |r| r.get(0),
    )?;
    if held == 0 {
        return Ok(());
    }
    ctx.tx.execute_batch("ALTER TABLE automation DROP COLUMN preamble;")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store_engine::schema;
    use crate::store_engine::schema_frozen::{frozen_or_panic, OLDEST_FROZEN_VERSION};

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = amenbo_scratch::scratch(&format!("migrate-{tag}"));
        dir
    }

    /// A store laid down from `ddl` and stamped at `stamp`.
    ///
    /// The DDL goes in **before the engine opens**, so genesis's `CREATE TABLE IF NOT EXISTS` leaves what
    /// is there alone and creates only what is missing around it — which is exactly what open does to a
    /// real store of that age, tables a later registry gained included. Building the store from this
    /// build's registry and undoing the difference afterwards is the one thing this must not do: the
    /// undo could only be driven by what the chain *declares* it added, and a column that reached the
    /// registry with no step would then be invisible to the fixture as well (`AMB-D-375`).
    fn store_declared_as(dir: &Path, ddl: &str, stamp: i64) -> StoreEngine {
        let path = dir.join("store.sqlite");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            // Raised the way a store is raised (`schema::genesis_sql`): the journal mode first, then the
            // rest in one transaction. Statement by statement in the rollback journal, the sixty-odd
            // objects here cost a durable write apiece — and this fixture builds one store per version of
            // the chain, per test, which is where the Windows leg's minutes were going.
            let (journal_mode, ddl) = schema::genesis_sql_from(ddl);
            conn.execute_batch(journal_mode).unwrap();
            conn.execute_batch(&format!("BEGIN;\n{ddl}\nCOMMIT;")).unwrap();
        }
        let engine = StoreEngine::open(&path).unwrap();
        engine
            .conn()
            .execute(
                "INSERT INTO store_meta (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                rusqlite::params![META_FORMAT_VERSION, stamp.to_string()],
            )
            .unwrap();
        assert_eq!(engine.format_version().unwrap(), stamp);
        engine
    }

    /// A store born at `version` and stamped there — the shape an older build left behind, which is what
    /// the chain exists to move, read from that version's frozen DDL.
    fn store_at(dir: &Path, version: i64) -> StoreEngine {
        store_declared_as(dir, frozen_or_panic(version), version)
    }

    /// A store **born** at `born` and carried by the chain to `stamp` — the other shape a version can
    /// legitimately have. A column that reached the registry before it had a step gives one version two
    /// real shapes: every new store of that window was born with the column, every older one arrives
    /// without it. [`store_at`] is the first; this is the second.
    fn store_born_at(dir: &Path, born: i64, stamp: i64) -> StoreEngine {
        store_declared_as(dir, frozen_or_panic(born), stamp)
    }

    /// The chain up to and including the step that ends at `to` — what a step's own test runs when a later
    /// one takes away what it wrote. v43 drops the plugin mechanism's tables, so a test that walked the
    /// whole chain to look at one of them would be proving the last step rather than the one it names.
    fn steps_through(to: i64) -> &'static [Step] {
        let n = STEPS.iter().position(|s| s.to == to).expect("no step ends at that version") + 1;
        &STEPS[..n]
    }

    /// A store at the baseline: the oldest one this build still opens, and so the one every step runs on.
    ///
    /// Its own shape is not in this repository's history — the history begins with the chain already at
    /// [`OLDEST_FROZEN_VERSION`] — so the oldest frozen shape stands in, stamped at the baseline. What
    /// that leaves untested is the shape across that one interval; what it carries faithfully is the
    /// data every step from the baseline works on, which is what the tests below assert.
    fn baseline_store(dir: &Path) -> StoreEngine {
        store_born_at(dir, OLDEST_FROZEN_VERSION, BASELINE_VERSION)
    }

    /// A store as this build creates one — born at the latest shape, with no step to run.
    fn current_store(dir: &Path) -> StoreEngine {
        let engine = StoreEngine::open(&dir.join("store.sqlite")).unwrap();
        engine.stamp_format_version().unwrap();
        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        engine
    }

    const ADD_COLUMN: &[Step] = &[Step {
        to: 3,
        name: "add store_meta_note",
        apply: Apply::Sql("CREATE TABLE store_meta_note (note TEXT NOT NULL);"),
    }];

    #[test]
    fn the_shipped_chain_is_well_formed_and_defines_the_format_version() {
        assert!(is_well_formed(STEPS));
        assert_eq!(LATEST_VERSION, crate::model::FORMAT_VERSION);
    }

    #[test]
    fn a_current_store_has_nothing_pending() {
        let dir = scratch("current");
        let engine = current_store(&dir);

        let run = run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert!(!run.migrated());
        assert_eq!(run, Run { from: LATEST_VERSION, to: LATEST_VERSION, applied: vec![] });
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The fixtures take their shape from the frozen files, and a store of one age is not a store of
    /// another. Every test below rests on that: the chain is asked to move a store an older build left
    /// behind, so a fixture built from *this* build's registry would hand the chain nothing to move and
    /// every step would pass over a store that already looked finished.
    ///
    /// Nothing in the fixture says out loud where its shape comes from, so this asks the question the
    /// only way that cannot be satisfied by accident: two ages must not build the same store. Swap the
    /// frozen text for `schema_sql()` and every age builds one shape, and this is what goes red.
    #[test]
    fn two_ages_do_not_build_the_same_store() {
        let objects = |engine: &StoreEngine| -> Vec<String> {
            let mut q = engine
                .conn()
                .prepare("SELECT type || ' ' || name || ' ' || COALESCE(sql, '') FROM sqlite_master ORDER BY 1")
                .unwrap();
            q.query_map([], |r| r.get::<_, String>(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        let oldest = scratch("ages-oldest");
        let newest = scratch("ages-newest");
        let old_shape = objects(&store_at(&oldest, OLDEST_FROZEN_VERSION));
        let new_shape = objects(&store_at(&newest, LATEST_VERSION));
        assert!(!old_shape.is_empty(), "the fixture builds something");
        assert_ne!(
            old_shape, new_shape,
            "a v{OLDEST_FROZEN_VERSION} fixture and a v{LATEST_VERSION} one came out identical — the \
             shape is no longer coming from the frozen files, and the chain has nothing left to move",
        );
    }

    /// The genesis DDL runs at open, and the chain runs on the engine that open returns — so the DDL
    /// necessarily meets an un-migrated store first. It must therefore name only what the **baseline**
    /// store already has: an index over a column a step adds would fail on exactly the store that step
    /// exists for, and it would fail at open, before the chain could rescue it. Re-running the whole
    /// batch over a baseline-shaped store is that check (`IF NOT EXISTS` makes the re-run a no-op where
    /// the object is already there, so what is left is whether every column it names resolves).
    ///
    /// If this goes red, the fix is not to move the DDL: put the index in the step that adds its column,
    /// beside the `ALTER TABLE`.
    #[test]
    fn the_genesis_ddl_applies_to_a_baseline_store() {
        let dir = scratch("genesis-ddl");
        let engine = baseline_store(&dir);

        engine
            .conn()
            .execute_batch(&crate::store_engine::schema::schema_sql())
            .expect("the genesis DDL names a column the baseline store does not have");

        std::fs::remove_dir_all(&dir).ok();
    }

    /// **A column declared in the registry with no step to carry it.** Every column the read model names
    /// must be on the table of a store the chain has finished with — a store an older build wrote, not one
    /// born from today's registry.
    ///
    /// This is the failure the chain exists to prevent and the only one it cannot notice by itself. A
    /// column added to the registry is there the instant a *new* store is created, so every test that
    /// makes its own store passes; the store that breaks is the one already on someone's disk, which no
    /// test and no reviewer ever sees — and "there is no step" is an absence, which does not show up in
    /// a diff. It has happened (`AMB-D-374`): a column reached the registry alone and every existing store
    /// failed at the first read of a task with `no such column`, all the way to a release.
    ///
    /// **Both halves of the registry.** The record tables ([`schema::DATASETS`]) and the plain ones
    /// ([`schema::PLAIN_TABLES`]) are laid down by the same genesis batch and so share the same hole:
    /// `CREATE TABLE IF NOT EXISTS` creates a table that is absent and touches one that is present, which
    /// is why a column added to either needs a step. The plain tables carry the outbox, the queue and the
    /// runner lease — state a read fails on as readily as a task's.
    ///
    /// The starting shape must come from the frozen DDL and not from this build's registry-minus-the-
    /// declared-diff: the subtraction can only remove what a step *says* it added, so the column with no
    /// step would never be taken off, and the check would pass on a store that already had it.
    ///
    /// **Every frozen version is a starting point, not just the baseline.** Genesis creates what a store
    /// is *missing* whole, from today's registry — so a table that came along after the baseline is born
    /// complete on a baseline store, new column included, and a check that started only there would be
    /// blind to exactly the tables the project keeps adding. The store that breaks is the one that already
    /// had the table, which is any store from the version the table arrived at onwards.
    ///
    /// If this goes red, the missing column is one the registry gained without a step. The fix is the
    /// step, not the registry: append one that carries existing stores, which bumps the version.
    #[test]
    fn every_column_the_registry_declares_survives_the_chain() {
        // The whole registry as one list of (table, the columns it declares). A record table's `id` is
        // implicit and never written as a field, so `all_columns` is what it owes; a plain table declares
        // every column it has, key included.
        let declared: Vec<(&str, Vec<&str>)> = schema::DATASETS
            .iter()
            .map(|d| (d.name, d.all_columns().map(|c| c.name).collect()))
            .chain(
                schema::PLAIN_TABLES
                    .iter()
                    .map(|p| (p.name, p.columns.iter().map(|c| c.name).collect())),
            )
            .collect();

        for born in OLDEST_FROZEN_VERSION..=LATEST_VERSION {
            let dir = scratch(&format!("registry-vs-chain-v{born}"));
            let engine = store_at(&dir, born);

            run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

            let mut missing: Vec<String> = Vec::new();
            for (table, owed) in &declared {
                let columns = {
                    let conn = engine.conn();
                    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info(?1)").unwrap();
                    let rows = stmt.query_map([table], |r| r.get::<_, String>(0)).unwrap();
                    rows.filter_map(|r| r.ok()).collect::<Vec<_>>()
                };
                assert!(!columns.is_empty(), "a store born at v{born} has no `{table}` table at all");
                // Every missing column is collected, not just the first: they are usually one change's
                // worth, and naming them together is what makes the one step to write obvious.
                missing.extend(
                    owed.iter()
                        .filter(|c| !columns.iter().any(|h| h == *c))
                        .map(|c| format!("{table}.{c}")),
                );
            }
            assert!(
                missing.is_empty(),
                "a store born at v{born} reaches v{LATEST_VERSION} without {} column(s) the registry \
                 declares: {}. Append a step that adds them (which bumps the version) — a store already \
                 on disk does not get them from the registry.",
                missing.len(),
                missing.join(", ")
            );
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    /// One table's declaration, as the store carries it.
    fn declared_sql(engine: &StoreEngine, table: &str) -> String {
        engine
            .conn()
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [table],
                |r| r.get(0),
            )
            .unwrap_or_else(|e| panic!("no declaration for `{table}`: {e}"))
    }

    /// **v10 on every shape the chain starts from** (`AMB-D-403`). A store born at any frozen version comes
    /// out of the chain declaring the same `ON DELETE` as one born from today's registry — which is the
    /// whole point of a step for a constraint that `CREATE TABLE IF NOT EXISTS` can never revisit.
    ///
    /// The check is on the clauses and not on the whole declaration, because two stores at one version
    /// legitimately carry their columns in different order (see [`admit_rejected_task_status`]); the count
    /// is what says every reference moved rather than the first one found.
    ///
    /// It also pins the exclusion the decision named: Amenbo's own per-project settings come out still
    /// cascading. A rewrite that swept the whole schema would take those too, silently, and only a delete
    /// op growing a sweep it never needed would eventually say so.
    #[test]
    fn the_chain_restricts_the_concept_references_and_leaves_the_settings_cascading() {
        for born in OLDEST_FROZEN_VERSION..=LATEST_VERSION {
            let dir = scratch(&format!("restrict-v{born}"));
            let engine = store_at(&dir, born);

            run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

            for (table, references) in RESTRICTED_TABLES {
                let sql = declared_sql(&engine, table);
                assert_eq!(
                    sql.matches(REFERENCE_RESTRICTS).count(),
                    *references,
                    "a store born at v{born} leaves `{table}` with the wrong number of restricted \
                     references:\n{sql}"
                );
                assert!(
                    !sql.contains(REFERENCE_CASCADES),
                    "a store born at v{born} still lets `{table}` be swept:\n{sql}"
                );
            }
            for table in ["secret", "project_notify"] {
                assert!(
                    declared_sql(&engine, table).contains(REFERENCE_CASCADES),
                    "a store born at v{born} stopped cascading `{table}`, which is Amenbo's own setting"
                );
            }
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    /// The version `dimension.applies_to` arrives at — the ages below it are the ones the seed exists
    /// for. Named rather than written into the loop bound so the test says which step it is about.
    const APPLIES_TO_VERSION: i64 = 32;

    /// **v32 on every shape the chain starts from** (`AMB-D-789`). Every axis an upgrading store holds
    /// comes out classifying `both`, which is how it was already being read.
    ///
    /// This step is the one that could not lean on its column's `DEFAULT` the way v27's and v29's did.
    /// A required text column defaults to `''`, the not-yet-written sentinel, and `''` is not one of the
    /// three values [`crate::model::DimensionAppliesTo::parse`] admits — so a bare `ALTER TABLE` would
    /// leave every existing axis unreadable, and the failure would surface as a hydration error on the
    /// first list after an upgrade rather than here.
    ///
    /// The ages at and above the column's own are left out on purpose: there the axis is born with the
    /// column and it is `ops::dimension` that fills it, which this fixture's raw `INSERT` bypasses.
    #[test]
    fn the_chain_leaves_every_existing_axis_classifying_both() {
        for born in OLDEST_FROZEN_VERSION..APPLIES_TO_VERSION {
            let dir = scratch(&format!("applies-to-v{born}"));
            let engine = store_at(&dir, born);
            engine
                .conn()
                .execute_batch(
                    "INSERT INTO project (id, name) VALUES (1, 'p');
                     INSERT INTO dimension (id, project_id, name) VALUES (1, 1, '占有');",
                )
                .unwrap();

            run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

            let seeded: String = engine
                .conn()
                .query_row("SELECT applies_to FROM dimension WHERE id = 1", [], |r| r.get(0))
                .unwrap();
            assert_eq!(
                seeded, "both",
                "a store born at v{born} came out of the chain with an axis no reader can hydrate"
            );
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    /// A store whose plugin table does not declare what v24 expects is **refused**, and refused before
    /// anything is written — the same posture v10 takes, and for the same reason.
    #[test]
    fn a_plugin_table_the_layer_step_does_not_recognise_stops_the_chain() {
        let dir = scratch("layer-unrecognised");
        let engine = store_at(&dir, 23);
        // A `plugin_enable` whose key was never declared the way the step reads it. It is last in the list,
        // so the tables ahead of it are what must be found untouched afterwards.
        engine
            .conn()
            .execute_batch(
                "PRAGMA writable_schema = ON;
                 UPDATE sqlite_master SET sql = replace(sql, 'project_id BIGINT NOT NULL DEFAULT 0', 'project_id BIGINT NOT NULL DEFAULT 1')
                  WHERE type = 'table' AND name = 'plugin_enable';
                 PRAGMA writable_schema = RESET;",
            )
            .unwrap();

        let err = run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap_err();
        assert!(
            matches!(
                err,
                super::super::StoreEngineError::UnrecognisedDdl { table: "plugin_enable", .. }
            ),
            "{err}"
        );
        assert!(
            declared_sql(&engine, "plugin_config").contains(PROJECT_KEY_REQUIRED),
            "the tables ahead of the one that stopped the step are untouched"
        );
        assert_eq!(engine.format_version().unwrap(), 23, "and the store is still where it was");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A store whose table does not declare what v10 expects is **refused**, and refused before anything is
    /// written: a half-restricted store would carry a version stamp saying the whole set had moved.
    #[test]
    fn a_table_the_restriction_step_does_not_recognise_stops_the_chain_with_nothing_written() {
        let dir = scratch("restrict-unrecognised");
        let engine = store_at(&dir, 9);
        // A `task_commit` that never declared the clause — the shape this step cannot speak for. It is late
        // in the list, so the tables ahead of it are what must be found untouched afterwards.
        engine
            .conn()
            .execute_batch(
                "PRAGMA writable_schema = ON;
                 UPDATE sqlite_master SET sql = replace(sql, 'ON DELETE CASCADE', 'ON DELETE NO ACTION')
                  WHERE type = 'table' AND name = 'task_commit';
                 PRAGMA writable_schema = RESET;",
            )
            .unwrap();

        let err = run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap_err();
        assert!(
            matches!(err, super::super::StoreEngineError::UnrecognisedDdl { table: "task_commit", .. }),
            "{err}"
        );
        assert!(
            declared_sql(&engine, "task_comment").contains(REFERENCE_CASCADES),
            "the tables ahead of the one that stopped the step are untouched"
        );
        assert_eq!(engine.format_version().unwrap(), 9, "and the store is still where it was");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The shipped chain, run on the oldest store this build opens: it lands, and it carries the store to
    /// the version this build says it can open.
    #[test]
    fn the_shipped_chain_carries_a_baseline_store_to_the_latest_version() {
        let dir = scratch("shipped");
        let engine = baseline_store(&dir);
        engine
            .conn()
            .execute("INSERT INTO store_meta (key, value) VALUES ('owner_account', 'P0')", [])
            .unwrap();

        let run = run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert!(run.migrated());
        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        assert_eq!(engine.get_meta("owner_account").unwrap(), None, "the orphan row is gone");
        engine
            .conn()
            .query_row("SELECT COUNT(status_changed_at) FROM decision", [], |r| r.get::<_, i64>(0))
            .expect("v5 put the decision status clock back");
        engine
            .conn()
            .query_row("SELECT COUNT(status_changed_at) FROM task", [], |r| r.get::<_, i64>(0))
            .expect("v6 put the task status clock back");
        engine
            .conn()
            .query_row("SELECT COUNT(established_at) FROM task_dependency", [], |r| r.get::<_, i64>(0))
            .expect("v7 put the edge's intent column back");
        engine
            .conn()
            .query_row("SELECT COUNT(linked_at) FROM decision_task_link", [], |r| r.get::<_, i64>(0))
            .expect("v7 put the link's intent column back");
        engine
            .conn()
            .query_row("SELECT COUNT(drawn_at) FROM decision_edge", [], |r| r.get::<_, i64>(0))
            .expect("v8 put the decision edge's intent column back");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The fold rule on its own: any `yes` wins, an all-`no` set folds to `no`, and an empty set stays
    /// unanswered (`None`), so a store never asked is not treated as having refused. A stray value the old
    /// `CHECK` should have refused takes no part.
    #[test]
    fn the_hook_consent_fold_takes_any_yes_and_leaves_an_empty_set_unanswered() {
        let s = |v: &[&str]| fold_answers(&v.iter().map(|x| x.to_string()).collect::<Vec<_>>());
        assert_eq!(s(&[]), None, "never asked stays unanswered");
        assert_eq!(s(&["no", "no"]), Some("no"), "all refusals fold to a refusal");
        assert_eq!(s(&["no", "yes", "no"]), Some("yes"), "one yes is a yes");
        assert_eq!(s(&["maybe"]), None, "a value the CHECK should have refused is not an answer");
    }

    /// v4 in full, on the store shape v3 left behind: a `hook_consent` table with a row per project. The
    /// answer must survive into `config.json`, every `no` must survive as a `hook_optout` row so a
    /// device-wide `yes` cannot reinstall where the user removed the hook, and the old table must be gone.
    #[test]
    fn the_hook_consent_fold_carries_the_answer_to_the_config_and_keeps_each_refusal() {
        let dir = scratch("hookfold");
        // A store that answered the hook question has been used, so a config.json is already there. Seed a
        // default one and give it a non-default field, to prove the fold adds its key without disturbing
        // the rest.
        {
            let cfg = crate::config::Config { language: Some("ja".to_string()), ..Default::default() };
            cfg.save(&dir.join("config.json")).unwrap();
        }
        let engine = store_at(&dir, 3);
        engine
            .conn()
            .execute_batch(
                // Real projects, because the old `hook_consent` (and the new `hook_optout`) reference
                // `project(id)` — the fold moves rows between two FK-guarded tables, so its inputs must
                // point at live projects, exactly as production data does. The table itself comes with
                // the v3 shape; a store that answered the question is one that had it.
                "INSERT INTO project (id, name) VALUES (1, 'A'), (2, 'B'), (3, 'C');
                 INSERT INTO hook_consent (project_id, answer) VALUES (1, 'yes'), (2, 'no'), (3, 'no');",
            )
            .unwrap();

        let run = run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();
        assert!(run.applied.iter().any(|s| s.contains("hook consent")), "v4 ran: {:?}", run.applied);
        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);

        // The device answer landed in the config beside the store, leaving the rest of it intact.
        let cfg = crate::config::Config::load(&dir.join("config.json"));
        assert_eq!(cfg.hook_consent, Some(crate::hooks::HookConsent::Yes), "one yes among the rows is a device yes");
        assert_eq!(cfg.language.as_deref(), Some("ja"), "the fold adds its key and disturbs nothing else");

        // Each refusal became an opt-out, so the two `no` projects stay as the user left them.
        let opted: Vec<i64> = {
            let conn = engine.conn();
            let mut stmt = conn.prepare("SELECT project_id FROM hook_optout ORDER BY project_id").unwrap();
            let rows = stmt.query_map([], |r| r.get::<_, i64>(0)).unwrap();
            rows.filter_map(|r| r.ok()).collect()
        };
        assert_eq!(opted, vec![2, 3], "every no is kept as an opt-out; the yes is not");

        // The old table is gone — the answer has one home now.
        let has_old: Option<String> = engine
            .conn()
            .query_row("SELECT name FROM sqlite_master WHERE type='table' AND name='hook_consent'", [], |r| r.get(0))
            .optional()
            .unwrap();
        assert_eq!(has_old, None, "the per-project table is retired");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The clause v9 rewrites, as every store from the baseline to v8 declares it.
    const NARROW_STATUS_SET: &str = " CHECK(status IN ('', 'todo', 'in_progress', 'done', 'blocked'))";

    /// v9 in full, on the store shape v8 left behind: `task.status` admits four values, and the terminal
    /// for work decided against (`AMB-D-397`) is not one of them.
    ///
    /// The rows around the task are the point. Widening a `CHECK` has no `ALTER TABLE`, and the
    /// rebuild-and-swap SQLite's documentation prescribes would drop a table six child tables reference
    /// with `ON DELETE CASCADE` — so this asserts the comment, the dependency and the commit anchor are
    /// still there afterwards. A step that took the documented route would pass every other assertion here
    /// and empty them.
    #[test]
    fn the_task_status_set_widens_without_disturbing_the_table_or_its_children() {
        let dir = scratch("task-status-widen");
        let engine = store_at(&dir, 8);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO task (id, title, status, project_id) VALUES (1, 'kept', 'todo', 1), (2, 'blocker', 'done', 1);
                 INSERT INTO task_comment (task_id, text) VALUES (1, 'why');
                 INSERT INTO task_dependency (task_id, blocked_by_id) VALUES (1, 2);
                 INSERT INTO task_commit (task_id, sha) VALUES (1, 'abc');",
            )
            .unwrap();
        let before = {
            let tx = engine.conn().unchecked_transaction().unwrap();
            column_names(&tx, "task").unwrap()
        };
        assert!(
            engine.conn().execute("UPDATE task SET status = 'rejected' WHERE id = 1", []).is_err(),
            "the store starts out refusing the value the step exists to admit"
        );

        // Stop at v9, the step this test is about, and read the shape there. Steps further along add
        // columns of their own (v21's `draft`), and folding those into the comparison would accuse v9 of
        // reshaping a table it only re-declared.
        let through_v9 = STEPS.iter().position(|s| s.to == 9).expect("v9 is in the chain") + 1;
        let v9 = run(&engine, &dir, &STEPS[..through_v9], &mut crate::progress::ignore).unwrap();
        assert!(v9.applied.iter().any(|s| s.contains("'rejected'")), "v9 ran: {:?}", v9.applied);
        let after = {
            let tx = engine.conn().unchecked_transaction().unwrap();
            column_names(&tx, "task").unwrap()
        };
        assert_eq!(before, after, "a constraint changed, not the shape");

        // Then the rest of the chain, so the store ends where every other store ends.
        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();
        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        engine
            .conn()
            .execute("UPDATE task SET status = 'rejected' WHERE id = 1", [])
            .expect("the widened set admits the new terminal");
        let count = |table: &str| {
            engine
                .conn()
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        assert_eq!(count("task"), 2, "no row moved");
        assert_eq!(count("task_comment"), 1, "the cascade never fired: the comment is still there");
        assert_eq!(count("task_dependency"), 1, "…and so is the dependency edge");
        assert_eq!(count("task_commit"), 1, "…and so is the commit anchor");
        assert!(
            engine.conn().execute("UPDATE task SET status = 'shipped' WHERE id = 1", []).is_err(),
            "the set is still closed — one value wider, not open"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A store whose `task` declaration does not carry the clause v9 rewrites is **refused**, not guessed
    /// at. The step edits the store's own DDL text in place, so the one thing it may never do is write a
    /// declaration over a table it did not recognise — that would leave the store describing itself
    /// wrongly, which is worse than a migration that stops with the pre-migration backup beside it.
    #[test]
    fn a_task_table_the_step_does_not_recognise_stops_the_chain() {
        let dir = scratch("task-status-unknown");
        let engine = store_declared_as(
            &dir,
            // v8's shape with the closed set struck off `status` — same columns, a declaration this
            // build never wrote.
            &frozen_or_panic(8).replace(NARROW_STATUS_SET, ""),
            8,
        );

        let err = run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap_err();

        assert!(matches!(err, super::super::StoreEngineError::UnrecognisedDdl { table: "task", .. }), "{err}");
        assert_eq!(engine.format_version().unwrap(), 8, "the failed step left the version where it was");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The clause v34 rewrites, as every store from the baseline to v33 declares it.
    /// `dimension`'s columns less the ones a step past v35 appends. The tests of v34 and v35 run the
    /// chain on to the latest, so those columns arrive too; what the two steps owe is to leave every
    /// column they found where it was.
    fn without_later_axis_columns(columns: Vec<String>) -> Vec<String> {
        const LATER: &[&str] = &["sequential"];
        columns.into_iter().filter(|c| !LATER.contains(&c.as_str())).collect()
    }

    const NARROW_CARDINALITY_SET: &str = " CHECK(cardinality IN ('', 'single'))";

    /// v34 in full, on the store shape v33 left behind: `dimension.cardinality` admits one value, and the
    /// axis's other answer (`AMB-D-826`) is not one of them.
    ///
    /// The rows hanging off the axis are the point, as they are in v9's test. Widening a `CHECK` has no
    /// `ALTER TABLE`, and the rebuild-and-swap SQLite prescribes would drop a table three tables reference
    /// with `RESTRICT` — so this asserts the value, the task assignment and the decision assignment are
    /// still there afterwards. A step that took the documented route would fail at the drop, or empty them.
    #[test]
    fn the_cardinality_set_widens_without_disturbing_the_axis_or_what_hangs_off_it() {
        let dir = scratch("cardinality-widen");
        let engine = store_at(&dir, 33);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO task (id, title, status, project_id) VALUES (1, 'classified', 'todo', 1);
                 INSERT INTO decision (id, title, project_id) VALUES (1, 'why', 1);
                 INSERT INTO dimension (id, project_id, name, cardinality, applies_to) \
                     VALUES (1, 1, 'プロダクト', 'single', 'both');
                 INSERT INTO dimension_value (id, dimension_id, name) VALUES (1, 1, 'Amenbo本体');
                 INSERT INTO task_dimension_value (task_id, dimension_id, value_id) VALUES (1, 1, 1);
                 INSERT INTO decision_dimension_value (decision_id, dimension_id, value_id) VALUES (1, 1, 1);",
            )
            .unwrap();
        let before = {
            let tx = engine.conn().unchecked_transaction().unwrap();
            column_names(&tx, "dimension").unwrap()
        };
        assert!(
            engine.conn().execute("UPDATE dimension SET cardinality = 'multi' WHERE id = 1", []).is_err(),
            "the store starts out refusing the value the step exists to admit"
        );

        let run = run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert!(run.applied.iter().any(|s| s.contains("cardinality")), "v34 ran: {:?}", run.applied);
        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let after = {
            let tx = engine.conn().unchecked_transaction().unwrap();
            column_names(&tx, "dimension").unwrap()
        };
        assert_eq!(before, without_later_axis_columns(after), "a constraint changed, not the shape");
        engine
            .conn()
            .execute("UPDATE dimension SET cardinality = 'multi' WHERE id = 1", [])
            .expect("the widened set admits the axis's other answer");
        let count = |table: &str| {
            engine
                .conn()
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        assert_eq!(count("dimension"), 1, "no row moved");
        assert_eq!(count("dimension_value"), 1, "the axis kept its values");
        assert_eq!(count("task_dimension_value"), 1, "…and the task is still classified");
        assert_eq!(count("decision_dimension_value"), 1, "…and so is the decision");
        assert!(
            engine.conn().execute("UPDATE dimension SET cardinality = 'many' WHERE id = 1", []).is_err(),
            "the set is still closed — one value wider, not open"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The v34 twin of v9's refusal: a `dimension` declaration the step does not recognise stops the
    /// chain rather than being written over, for the reason that test gives.
    #[test]
    fn a_dimension_table_the_step_does_not_recognise_stops_the_chain() {
        let dir = scratch("cardinality-unknown");
        let engine = store_declared_as(
            &dir,
            &frozen_or_panic(33).replace(NARROW_CARDINALITY_SET, ""),
            33,
        );

        let err = run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap_err();

        assert!(
            matches!(err, super::super::StoreEngineError::UnrecognisedDdl { table: "dimension", .. }),
            "{err}"
        );
        assert_eq!(engine.format_version().unwrap(), 33, "the failed step left the version where it was");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The clause v35 rewrites, as every store from the baseline to v34 declares it.
    const NARROW_ROLE_SET: &str = " CHECK(role IN ('', 'none', 'time_axis'))";

    /// v35 in full, on the store shape v34 left behind: `dimension.role` knows two nominations and no
    /// value carries a `closed` flag (`AMB-D-829`). Both halves are one step, so both are asserted from
    /// one run — and the rows hanging off the axis are asserted with them, for the reason v9's and v34's
    /// tests give: the declaration is rewritten in place precisely because the rebuild SQLite prescribes
    /// would fire the `RESTRICT` of the three tables referencing `dimension`.
    ///
    /// **The values in the store come out open.** `0` is the column's default and what every value in an
    /// upgrading store means — nothing could have closed one — so there is nothing to backfill and
    /// nothing that quietly changed meaning.
    #[test]
    fn the_role_set_widens_and_every_value_arrives_open() {
        let dir = scratch("closable-role");
        let engine = store_at(&dir, 34);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO task (id, title, status, project_id) VALUES (1, 'classified', 'todo', 1);
                 INSERT INTO decision (id, title, project_id) VALUES (1, 'why', 1);
                 INSERT INTO dimension (id, project_id, name, cardinality, role, applies_to) \
                     VALUES (1, 1, 'リリース', 'single', 'none', 'both');
                 INSERT INTO dimension_value (id, dimension_id, name) VALUES (1, 1, 'v19');
                 INSERT INTO task_dimension_value (task_id, dimension_id, value_id) VALUES (1, 1, 1);
                 INSERT INTO decision_dimension_value (decision_id, dimension_id, value_id) VALUES (1, 1, 1);",
            )
            .unwrap();
        let before = {
            let tx = engine.conn().unchecked_transaction().unwrap();
            column_names(&tx, "dimension").unwrap()
        };
        assert!(
            engine.conn().execute("UPDATE dimension SET role = 'closable' WHERE id = 1", []).is_err(),
            "the store starts out refusing the nomination the step exists to admit"
        );

        let run = run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert!(run.applied.iter().any(|s| s.contains("closed")), "v35 ran: {:?}", run.applied);
        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let after = {
            let tx = engine.conn().unchecked_transaction().unwrap();
            column_names(&tx, "dimension").unwrap()
        };
        assert_eq!(
            before,
            without_later_axis_columns(after),
            "on `dimension` a constraint changed, not the shape"
        );
        engine
            .conn()
            .execute("UPDATE dimension SET role = 'closable' WHERE id = 1", [])
            .expect("the widened set admits the nomination");
        assert!(
            engine.conn().execute("UPDATE dimension SET role = 'retired' WHERE id = 1", []).is_err(),
            "the set is still closed — one nomination wider, not open"
        );

        let closed: i64 = engine
            .conn()
            .query_row("SELECT closed FROM dimension_value WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(closed, 0, "the value the store already held arrives open");
        assert!(
            engine.conn().execute("UPDATE dimension_value SET closed = 2 WHERE id = 1", []).is_err(),
            "and the flag holds itself to a truth value"
        );
        let count = |table: &str| {
            engine
                .conn()
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        assert_eq!(count("dimension"), 1, "no row moved");
        assert_eq!(count("dimension_value"), 1, "the axis kept its values");
        assert_eq!(count("task_dimension_value"), 1, "…and the task is still classified");
        assert_eq!(count("decision_dimension_value"), 1, "…and so is the decision");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The v35 twin of the refusal above: a `dimension` declaration carrying neither the narrow role set
    /// nor the wide one stops the chain rather than being written over.
    #[test]
    fn a_dimension_role_the_step_does_not_recognise_stops_the_chain() {
        let dir = scratch("closable-unknown");
        let engine =
            store_declared_as(&dir, &frozen_or_panic(34).replace(NARROW_ROLE_SET, ""), 34);

        let err = run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap_err();

        assert!(
            matches!(err, super::super::StoreEngineError::UnrecognisedDdl { table: "dimension", .. }),
            "{err}"
        );
        assert_eq!(engine.format_version().unwrap(), 34, "the failed step left the version where it was");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v11 in full, on the store shape v10 left behind: an outbox whose rows carry no project. The column
    /// arrives, the events already sitting there keep every field they had, and their project reads back
    /// as `NULL` — the honest word for a routing fact nobody wrote down at the time. Filling it in now by
    /// re-reading the record is exactly the guess `AMB-D-405` removed, and on the row that matters most (a
    /// deletion) there is no record left to read.
    #[test]
    fn the_outbox_gains_a_project_column_and_leaves_the_events_already_in_it_alone() {
        let dir = scratch("outbox-project");
        let engine = store_at(&dir, 10);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO plugin_outbox (id, event, record_id, actor, at, new_state)
                     VALUES (1, 'task.deleted', 7, 'ai', '2026-07-26T09:00:00Z', NULL),
                            (2, 'task.status_changed', 8, 'human', '2026-07-26T09:00:01Z', 'in_progress');",
            )
            .unwrap();

        let run = run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert!(run.applied.iter().any(|s| s.contains("plugin_outbox.project")), "v11 ran: {:?}", run.applied);
        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let rows: Vec<(i64, String, Option<i64>)> = {
            let conn = engine.conn();
            let mut stmt = conn.prepare("SELECT id, event, project FROM outbox ORDER BY id").unwrap();
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
            rows.filter_map(|r| r.ok()).collect()
        };
        assert_eq!(
            rows,
            vec![(1, "task.deleted".to_string(), None), (2, "task.status_changed".to_string(), None)],
            "the events that were already there keep their fields and gain an unstamped project",
        );
        engine
            .conn()
            .execute(
                "INSERT INTO outbox (event, record_id, actor, at, project)
                     VALUES ('task.created', 9, 'ai', '2026-07-26T09:00:02Z', 3)",
                [],
            )
            .expect("what is emitted from here on can carry its project");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Lay a plugin's body down where the handover looks for it — the directory is the whole of what
    /// says a plugin was installed on this device.
    fn plugin_body(dir: &Path, name: &str) {
        let home = dir.join("plugins").join(name);
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("manifest.yaml"), b"name: x\n").unwrap();
    }

    /// One `secret` row's value, by the address the body keeps it at.
    fn secret_at(engine: &StoreEngine, area: &str, owner: Option<i64>, field: &str) -> Option<String> {
        engine
            .conn()
            .query_row(
                "SELECT value FROM secret \
                 WHERE project_id IS NULL AND area = ?1 AND COALESCE(owner_id, 0) = ?2 AND field_key = ?3",
                rusqlite::params![area, owner.unwrap_or(0), field],
                |r| r.get::<_, String>(0),
            )
            .ok()
    }

    /// v42 in full: two projects sending through one Slack channel, a third on its own relay.
    ///
    /// The shelf holds one row per connection, not one per project — which is the whole reason it is a
    /// shelf — and each project selects what it had. What the plugin reported is what the project
    /// reports afterwards: the six a project starts with are nobody's answer, and the ticked set is.
    #[test]
    fn what_the_notifiers_carried_lands_on_the_shelf_and_each_project_selects_its_own() {
        let dir = scratch("handover-notify");
        let engine = store_at(&dir, 41);
        plugin_body(&dir, "slack");
        plugin_body(&dir, "mail");
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'alpha'), (2, 'beta'), (3, 'gamma');
                 INSERT INTO plugin_enable (project_id, plugin)
                     VALUES (1, 'slack'), (3, 'mail');
                 INSERT INTO plugin_secret (project_id, plugin, field_key, value) VALUES
                     (1, 'slack', 'webhook_url', 'https://hooks.example/one'),
                     (2, 'slack', 'webhook_url', 'https://hooks.example/one'),
                     (3, 'mail', 'smtp_password', 'pw');
                 INSERT INTO plugin_config (project_id, plugin, field_key, value) VALUES
                     (1, 'slack', 'events', 'task.done,comment.added'),
                     (3, 'mail', 'smtp_host', 'smtp.example'),
                     (3, 'mail', 'smtp_port', '587'),
                     (3, 'mail', 'smtp_user', 'alice@example.com'),
                     (3, 'mail', 'from', 'alice@example.com'),
                     (3, 'mail', 'to', 'team@example.com');",
            )
            .unwrap();

        // Stopped at v42: the next step takes the tables this reads what is left in away.
        let run = run(&engine, &dir, steps_through(42), &mut crate::progress::ignore).unwrap();
        assert!(run.applied.iter().any(|s| s.contains("into the body")), "v42 ran: {:?}", run.applied);
        assert_eq!(engine.format_version().unwrap(), 42);

        // Two connections, two rows — the webhook the first two projects shared is on the shelf once.
        let shelf: Vec<(i64, String, String, i64)> = {
            let mut stmt = engine
                .conn()
                .prepare("SELECT id, kind, name, is_default FROM notify_target ORDER BY id")
                .unwrap();
            let rows = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .unwrap();
            rows.filter_map(std::result::Result::ok).collect()
        };
        assert_eq!(
            shelf,
            vec![
                (1, "slack".to_string(), "Slack".to_string(), 1),
                (2, "mail".to_string(), "Mail".to_string(), 0),
            ],
            "one row per connection, named by kind, the first one marked",
        );
        assert_eq!(
            secret_at(&engine, "notify", Some(1), "webhook_url").as_deref(),
            Some("https://hooks.example/one"),
            "the webhook is in the table no road out walks",
        );
        assert_eq!(secret_at(&engine, "notify", Some(2), "smtp_password").as_deref(), Some("pw"));

        let relay: (Option<String>, Option<i64>, Option<String>, Option<String>) = engine
            .conn()
            .query_row(
                "SELECT smtp_host, smtp_port, smtp_user, mail_from FROM notify_target WHERE id = 2",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            relay,
            (
                Some("smtp.example".to_string()),
                Some(587),
                Some("alice@example.com".to_string()),
                Some("alice@example.com".to_string()),
            ),
        );

        let notify = |project: i64| -> (i64, String) {
            engine
                .conn()
                .query_row(
                    "SELECT enabled, mail_to FROM project_notify WHERE project_id = ?1",
                    [project],
                    |r| Ok((r.get(0).unwrap(), r.get(1).unwrap())),
                )
                .unwrap()
        };
        assert_eq!(notify(1), (1, String::new()), "the project that had it on has it on");
        assert_eq!(notify(2), (0, String::new()), "and the one that never turned it on is off");
        assert_eq!(notify(3), (1, "team@example.com".to_string()), "`to` becomes the project's own");

        let selected = |project: i64| -> Vec<i64> {
            let mut stmt = engine
                .conn()
                .prepare("SELECT target_id FROM project_notify_target WHERE project_id = ?1 ORDER BY target_id")
                .unwrap();
            let rows = stmt.query_map([project], |r| r.get::<_, i64>(0)).unwrap();
            rows.filter_map(std::result::Result::ok).collect()
        };
        assert_eq!(selected(1), vec![1]);
        assert_eq!(selected(2), vec![1], "both projects reach the one shelved webhook");
        assert_eq!(selected(3), vec![2]);

        let events = |project: i64| -> Vec<String> {
            let mut stmt = engine
                .conn()
                .prepare("SELECT event FROM project_notify_event WHERE project_id = ?1 ORDER BY event")
                .unwrap();
            let rows = stmt.query_map([project], |r| r.get::<_, String>(0)).unwrap();
            rows.filter_map(std::result::Result::ok).collect()
        };
        assert_eq!(
            events(1),
            vec!["comment.added".to_string(), "task.done".to_string()],
            "what was ticked is what is reported",
        );
        assert_eq!(
            events(3).len(),
            6,
            "a project that ticked nothing reports what the plugin reported for it: {:?}",
            events(3),
        );

        // The plugins are gone, bodies and rows together.
        for plugin in ["slack", "mail"] {
            assert!(!dir.join("plugins").join(plugin).exists(), "{plugin}'s body is taken away");
        }
        let left: i64 = engine
            .conn()
            .query_row(
                "SELECT (SELECT COUNT(*) FROM plugin_config) + (SELECT COUNT(*) FROM plugin_secret) \
                      + (SELECT COUNT(*) FROM plugin_enable)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(left, 0, "nothing of the four is left in the tables");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The Viewer's three keys move to the device's own address, and the switch is written **only** where
    /// the plugin was installed and turned off. An absent switch reads as on, which is right for every
    /// device that never stood a server up — so writing one there would be inventing an answer.
    #[test]
    fn the_viewers_keys_move_and_only_a_switch_that_was_off_is_written() {
        let dir = scratch("handover-viewer-off");
        let engine = store_at(&dir, 41);
        plugin_body(&dir, "viewer");
        engine
            .conn()
            .execute_batch(
                "INSERT INTO plugin_config (project_id, plugin, field_key, value)
                     VALUES (NULL, 'viewer', 'worker_url', 'https://amenbo.workers.dev');
                 INSERT INTO plugin_secret (project_id, plugin, field_key, value) VALUES
                     (NULL, 'viewer', 'auth_token', 'the-token'),
                     (NULL, 'viewer', 'encryption_key', 'the-key');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(
            secret_at(&engine, "viewer", None, "worker_url").as_deref(),
            Some("https://amenbo.workers.dev"),
        );
        assert_eq!(secret_at(&engine, "viewer", None, "auth_token").as_deref(), Some("the-token"));
        assert_eq!(
            secret_at(&engine, "viewer", None, "encryption_key").as_deref(),
            Some("the-key"),
            "the key without which every paired phone reads nothing",
        );
        let sending: Option<i64> =
            engine.conn().query_row("SELECT sending FROM viewer_switch", [], |r| r.get(0)).ok();
        assert_eq!(sending, Some(0), "installed and never enabled: the switch says off");
        std::fs::remove_dir_all(&dir).ok();

        // The same device with the plugin enabled writes no switch at all.
        let dir = scratch("handover-viewer-on");
        let engine = store_at(&dir, 41);
        plugin_body(&dir, "viewer");
        engine
            .conn()
            .execute_batch("INSERT INTO plugin_enable (project_id, plugin) VALUES (NULL, 'viewer');")
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        let rows: i64 =
            engine.conn().query_row("SELECT COUNT(*) FROM viewer_switch", [], |r| r.get(0)).unwrap();
        assert_eq!(rows, 0, "an absent switch is the answer for a device that was carrying");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The Viewer's keys ride the whole chain — and go with the project they were written under.
    ///
    /// **The chain is not where a store loses them.** The step that carries them starts at v42, and the
    /// test above it stands a store at v41 to read that step alone; what a store actually does is arrive
    /// from far below, through every step between. This walks that: a store shaped as one left by the
    /// build before the plugins were taken in, carried the whole way, with the keys landing where the
    /// body reads them.
    ///
    /// **Both places they could have been written.** The Viewer declared itself the device's
    /// (`AMB-D-601`), and builds before that layer existed wrote its settings under a project
    /// (`AMB-D-434`). Either is carried, which is what `device_or_any` is for.
    ///
    /// **And the one way they go missing quietly.** These two tables keep their `ON DELETE CASCADE` on
    /// the project — deliberately, as Amenbo's own settings for a project rather than rows standing for
    /// a concept (`RESTRICTED_TABLES`, `AMB-D-403`) — so a store that wrote them under a project and
    /// later deleted that project reaches the carrying step with nothing in hand. Nothing is said about
    /// it at the time or afterwards: an absent row and an absent table read alike here, and both read as
    /// a device that never had the plugin.
    #[test]
    fn the_viewers_keys_ride_the_whole_chain_and_go_with_a_deleted_project() {
        // Where the row was written, and whether the project it hangs on is still there when the chain
        // runs. The last of the three is the shape with nothing to carry.
        for (tag, project, kept) in
            [("device", "NULL", true), ("project", "1", true), ("project-deleted", "1", false)]
        {
            let dir = scratch(&format!("handover-viewer-chain-{tag}"));
            // The oldest shape that already has the layer key open (`AMB-D-601`), which is where a store
            // carrying the Viewer's own settings would have been written.
            let engine = store_at(&dir, 27);
            plugin_body(&dir, "viewer");
            engine
                .conn()
                .execute_batch(&format!(
                    "INSERT INTO project (id, name) VALUES (1, 'alpha');
                     INSERT INTO plugin_config (project_id, plugin, field_key, value)
                         VALUES ({project}, 'viewer', 'worker_url', 'https://carried.workers.dev');
                     INSERT INTO plugin_secret (project_id, plugin, field_key, value) VALUES
                         ({project}, 'viewer', 'auth_token', 'the-token'),
                         ({project}, 'viewer', 'encryption_key', 'the-key');",
                ))
                .unwrap();
            if !kept {
                engine.conn().execute_batch("DELETE FROM project WHERE id = 1;").unwrap();
            }

            run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

            let want = kept.then_some("https://carried.workers.dev");
            assert_eq!(
                secret_at(&engine, "viewer", None, "worker_url").as_deref(),
                want,
                "the address, carried from 27 ({tag})",
            );
            assert_eq!(
                secret_at(&engine, "viewer", None, "auth_token").as_deref(),
                kept.then_some("the-token"),
                "the token ({tag})",
            );
            assert_eq!(
                secret_at(&engine, "viewer", None, "encryption_key").as_deref(),
                kept.then_some("the-key"),
                "the key without which every paired phone reads nothing ({tag})",
            );
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    /// A device that never installed one of the four is carried past this step untouched: no shelf, no
    /// project rows, and nothing for a surface to announce.
    #[test]
    fn a_device_that_never_had_a_plugin_is_left_exactly_as_it_was() {
        let dir = scratch("handover-none");
        let engine = store_at(&dir, 41);
        engine.conn().execute_batch("INSERT INTO project (id, name) VALUES (1, 'alpha');").unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        let raised: i64 = engine
            .conn()
            .query_row(
                "SELECT (SELECT COUNT(*) FROM notify_target) + (SELECT COUNT(*) FROM project_notify) \
                      + (SELECT COUNT(*) FROM secret) + (SELECT COUNT(*) FROM viewer_switch)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(raised, 0);
        let note: Option<String> = engine
            .conn()
            .query_row("SELECT value FROM store_meta WHERE key = 'plugins_carried_in'", [], |r| r.get(0))
            .ok();
        assert_eq!(note, None, "nothing was carried, so there is nothing to say");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// What the handover leaves for the surfaces to say once: which plugins were on this device, and how
    /// much came across. `worktree` is in the list and carries nothing — it never had a setting, and the
    /// person still wants to be told where it went.
    #[test]
    fn the_handover_leaves_an_account_for_the_surfaces_to_read() {
        let dir = scratch("handover-note");
        let engine = store_at(&dir, 41);
        plugin_body(&dir, "worktree");
        plugin_body(&dir, "slack");
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'alpha');
                 INSERT INTO plugin_enable (project_id, plugin) VALUES (1, 'slack');
                 INSERT INTO plugin_secret (project_id, plugin, field_key, value)
                     VALUES (1, 'slack', 'webhook_url', 'https://hooks.example/one');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        let note: String = engine
            .conn()
            .query_row("SELECT value FROM store_meta WHERE key = 'plugins_carried_in'", [], |r| r.get(0))
            .unwrap();
        let note: serde_json::Value = serde_json::from_str(&note).unwrap();
        assert_eq!(note["plugins"], serde_json::json!(["slack", "worktree"]));
        assert_eq!(note["targets"], 1);
        assert_eq!(note["projects"], 1);
        assert_eq!(note["viewer"], false);
        assert_eq!(note["told"], serde_json::json!([]), "nobody has been told yet");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v12 in full, on the store shape v11 left behind: queues whose rows carry no project. The column
    /// arrives, the rows waiting on a queue keep every field they had, and their project reads back as
    /// `NULL` — they were fanned out before anyone wrote it down, and a project-scoped subscription fires
    /// nothing for them rather than the fan-out's answer being invented here.
    #[test]
    fn the_queue_gains_a_project_column_and_leaves_the_rows_already_on_it_alone() {
        let dir = scratch("queue-project");
        let engine = store_at(&dir, 11);
        engine
            .conn()
            .execute_batch(
                // A third party's plugin: v42 sweeps the queue of the four Amenbo published, and this
                // test is about the column rather than about whose row is on it.
                "INSERT INTO plugin_queue (id, plugin, face, event, record_id, actor, at, new_state)
                     VALUES (1, 'notes', 'cli', 'task.deleted', 7, 'ai', '2026-07-26T09:00:00Z', NULL);",
            )
            .unwrap();

        let run = run(&engine, &dir, steps_through(42), &mut crate::progress::ignore).unwrap();

        assert!(run.applied.iter().any(|s| s.contains("plugin_queue.project")), "v12 ran: {:?}", run.applied);
        assert_eq!(engine.format_version().unwrap(), 42, "the chain stopped where this test looks");
        let row: (String, String, Option<i64>) = engine
            .conn()
            .query_row("SELECT plugin, event, project FROM plugin_queue", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert_eq!(
            row,
            ("notes".to_string(), "task.deleted".to_string(), None),
            "the row that was already queued keeps its fields and gains an unstamped project",
        );
        engine
            .conn()
            .execute(
                "INSERT INTO plugin_queue (plugin, face, event, record_id, actor, at, project)
                     VALUES ('notes', 'cli', 'task.created', 9, 'ai', '2026-07-26T09:00:02Z', 3)",
                [],
            )
            .expect("what is fanned out from here on can carry its project");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v15 in full, on the store shape v14 left behind: a machine default in `config.json` and a secret in
    /// `plugin-secrets.json`, with two projects to carry them to. Both land as each project's own row —
    /// the machine default *was* what a project without one of its own ran on, so writing it per project
    /// is that sentence, not a guess — a project that had answered for itself keeps its answer, and the
    /// two user-area homes are gone afterwards.
    #[test]
    fn the_plugins_settings_move_into_every_projects_rows_and_the_user_area_homes_go() {
        let dir = scratch("plugin-settings-move");
        let engine = store_at(&dir, 14);
        engine
            .conn()
            .execute_batch(
                // A third party's plugin throughout: v42 carries the four Amenbo published into the
                // body and takes their rows away, and what is under test here is the carrying v15 did.
                "INSERT INTO project (id, name) VALUES (1, 'alpha'), (2, 'beta');
                 INSERT INTO plugin_config (id, project_id, plugin, field_key, value, created_at, updated_at)
                     VALUES (1, 2, 'notes', 'events', 'answered-for-itself',
                             '2026-07-26T09:00:00Z', '2026-07-26T09:00:00Z');",
            )
            .unwrap();
        std::fs::write(
            dir.join("config.json"),
            br#"{"language":"ja","plugin_config":{"notes":{"events":"push"}}}"#,
        )
        .unwrap();
        std::fs::write(dir.join("plugin-secrets.json"), br#"{"notes":{"token":"s3cret"}}"#).unwrap();

        let run = run(&engine, &dir, steps_through(42), &mut crate::progress::ignore).unwrap();

        assert!(run.applied.iter().any(|s| s.contains("into each project's rows")), "{:?}", run.applied);
        assert_eq!(engine.format_version().unwrap(), 42, "the chain stopped where this test looks");

        let value = |table: &str, project: i64, key: &str| -> Option<String> {
            engine
                .conn()
                .query_row(
                    &format!(
                        "SELECT value FROM {table} WHERE project_id = ?1 AND plugin = 'notes' AND field_key = ?2"
                    ),
                    rusqlite::params![project, key],
                    |r| r.get::<_, String>(0),
                )
                .ok()
        };
        assert_eq!(value("plugin_config", 1, "events").as_deref(), Some("push"), "the default is carried");
        assert_eq!(
            value("plugin_config", 2, "events").as_deref(),
            Some("answered-for-itself"),
            "the project that had its own answer keeps it",
        );
        assert_eq!(value("plugin_secret", 1, "token").as_deref(), Some("s3cret"));
        assert_eq!(value("plugin_secret", 2, "token").as_deref(), Some("s3cret"));

        // The homes are gone, and what else `config.json` held is untouched.
        assert!(!dir.join("plugin-secrets.json").exists(), "the secret file is taken away");
        let config = std::fs::read_to_string(dir.join("config.json")).unwrap();
        assert!(!config.contains("plugin_config"), "the config key is gone: {config}");
        assert!(config.contains("language"), "and nothing else in the file moved: {config}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A store with no project carries the values nowhere — there was never anything a plugin could have
    /// fired for — and the migration is still the end of the user-area homes. Where they were carried to is
    /// no longer readable here: v43 takes those tables away, and what stays true across the whole chain is
    /// that neither file outlives it.
    #[test]
    fn a_store_with_no_project_still_loses_the_user_area_homes() {
        let dir = scratch("plugin-settings-no-project");
        let engine = store_at(&dir, 14);
        std::fs::write(dir.join("config.json"), br#"{"plugin_config":{"notes":{"events":"push"}}}"#).unwrap();
        std::fs::write(dir.join("plugin-secrets.json"), br#"{"notes":{"token":"s3cret"}}"#).unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert!(!dir.join("plugin-secrets.json").exists());
        let config = std::fs::read_to_string(dir.join("config.json")).unwrap();
        assert!(!config.contains("plugin_config"), "the config key is gone: {config}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A store that predates the `hook_consent` table (nobody ever answered) migrates cleanly and leaves
    /// the device unanswered — the fold invents no answer where there was none to carry.
    #[test]
    fn the_hook_consent_fold_leaves_an_unasked_store_unasked() {
        let dir = scratch("hookfold-empty");
        let engine = store_at(&dir, 3);
        // No hook_consent table at all — the shape of a store born before the feature.
        engine.conn().execute_batch("DROP TABLE IF EXISTS hook_consent;").unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        assert_eq!(crate::config::Config::load(&dir.join("config.json")).hook_consent, None, "nothing to carry");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v5 in full, on the store shape v4 left behind: a `decision` table with no status clock. Every
    /// existing row must come out of it seeded — a settled decision at the instant it was settled, one
    /// still under discussion at its creation — because the reopen axis (`AMB-D-373`) compares against this
    /// column and a NULL is a decision it would never judge. A row still mid-create carries `''` rather
    /// than an instant, and `''` is not one: it seeds to NULL rather than to a value the column's own
    /// `CHECK` would refuse.
    #[test]
    fn the_decision_status_clock_is_seeded_from_when_each_decision_was_settled() {
        let dir = scratch("decision-status-clock");
        let engine = store_at(&dir, 4);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO decision (id, project_id, title, body, status, decided_at, created_at, updated_at) VALUES
                     (1, 1, 'settled',  '', 'accepted', '2026-01-02T03:04:05Z', '2025-12-01T00:00:00Z', '2026-01-02T03:04:05Z'),
                     (2, 1, 'proposed', '', 'proposed', NULL,                   '2025-11-01T00:00:00Z', '2025-11-01T00:00:00Z'),
                     (3, 1, '',         '', '',         NULL,                   '',                     '');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        let seeded: Vec<(i64, Option<String>)> = {
            let conn = engine.conn();
            let mut stmt =
                conn.prepare("SELECT id, status_changed_at FROM decision ORDER BY id").unwrap();
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            rows.filter_map(|r| r.ok()).collect()
        };
        assert_eq!(
            seeded,
            vec![
                (1, Some("2026-01-02T03:04:05Z".to_string())),
                (2, Some("2025-11-01T00:00:00Z".to_string())),
                (3, None),
            ],
            "settled rows seed from decided_at, unsettled ones from their creation, and `''` is no instant"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v6 on the store every earlier build wrote: `task` without the status clock. The column has to be
    /// there afterwards — a read of any task names it — and every existing row has to come out `NULL`,
    /// which is the column's own word for "this task predates it" and what keeps the whole backlog from
    /// warning at once on a date that was never true.
    #[test]
    fn the_task_status_clock_lands_on_a_store_that_never_had_it() {
        let dir = scratch("task-status-clock");
        // Born before the registry declared the column (v3), carried by the chain to v5 — the older of
        // the two shapes a v5 store has, and the one v6 exists for.
        let engine = store_born_at(&dir, 3, 5);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO task (id, title, status, created_at, updated_at)
                 VALUES (1, 'reserved long ago', 'in_progress', '2025-01-01T00:00:00Z', '2025-01-01T00:00:00Z');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        let clock: Option<String> = engine
            .conn()
            .query_row("SELECT status_changed_at FROM task WHERE id = 1", [], |r| r.get(0))
            .expect("v6 put the column there");
        assert_eq!(clock, None, "a task that predates the column is left saying so, not dated by a guess");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The same step on the *other* shape of v5 store: one born with the column — which is the shape v5's
    /// frozen DDL carries, the registry having declared it two versions before any step did. Both are real
    /// stores at the same version, and the step has to pass over this one rather than take the migration
    /// down with a duplicate column.
    #[test]
    fn the_task_status_clock_step_passes_over_a_store_that_already_has_it() {
        let dir = scratch("task-status-clock-born-with");
        let engine = store_at(&dir, 5);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO task (id, title, status, status_changed_at, created_at, updated_at)
                 VALUES (1, 'reserved', 'in_progress', '2026-07-01T00:00:00Z', '2025-01-01T00:00:00Z', '2025-01-01T00:00:00Z');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION, "the run got all the way through");
        let clock: Option<String> = engine
            .conn()
            .query_row("SELECT status_changed_at FROM task WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(clock.as_deref(), Some("2026-07-01T00:00:00Z"), "and left what the store already held");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v7 in full, on the store shape v6 left behind: premise edges with no intent column. Every existing
    /// row must come out of it seeded from `created_at` — the instant it was in fact drawn, these tables
    /// having no UPDATE path — because the premise-change judgement (`AMB-D-372`) now reads only the intent
    /// column, and a NULL there is a premise it would never flag. A row caught mid-create carries `''`
    /// rather than an instant, and `''` is not one: it seeds to NULL rather than to a value the column's own
    /// `CHECK` would refuse.
    #[test]
    fn the_premise_edges_are_seeded_from_when_each_row_was_written() {
        let dir = scratch("premise-intent-columns");
        let engine = store_at(&dir, 6);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO task (id, project_id, title, created_at, updated_at) VALUES
                     (1, 1, 'held', '2025-10-01T00:00:00Z', '2025-10-01T00:00:00Z'),
                     (2, 1, 'blocker', '2025-10-01T00:00:00Z', '2025-10-01T00:00:00Z');
                 INSERT INTO decision (id, project_id, title, body, status, created_at, updated_at) VALUES
                     (1, 1, 'd', '', 'proposed', '2025-10-01T00:00:00Z', '2025-10-01T00:00:00Z');
                 INSERT INTO task_dependency (id, task_id, blocked_by_id, created_at, updated_at) VALUES
                     (1, 1, 2, '2026-02-03T04:05:06Z', '2026-02-03T04:05:06Z'),
                     (2, 2, 1, '',                     '');
                 INSERT INTO decision_task_link (id, decision_id, task_id, created_at, updated_at) VALUES
                     (1, 1, 1, '2026-03-04T05:06:07Z', '2026-03-04T05:06:07Z');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        let seeded = |table: &str, column: &str| -> Vec<(i64, Option<String>)> {
            let conn = engine.conn();
            let mut stmt = conn.prepare(&format!("SELECT id, {column} FROM {table} ORDER BY id")).unwrap();
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            rows.filter_map(|r| r.ok()).collect()
        };
        assert_eq!(
            seeded("task_dependency", "established_at"),
            vec![(1, Some("2026-02-03T04:05:06Z".to_string())), (2, None)],
            "an edge is seeded at the instant it was drawn, and `''` is no instant"
        );
        assert_eq!(
            seeded("decision_task_link", "linked_at"),
            vec![(1, Some("2026-03-04T05:06:07Z".to_string()))],
            "a link is seeded at the instant it was drawn"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v71 in full, on the store shape v70 left behind: step executions with nowhere to say a report was
    /// kept off its task. Every one already written reads as a report that was not.
    #[test]
    fn every_step_execution_already_written_kept_nothing_back() {
        let dir = scratch("run-step-report-withheld");
        let engine = store_at(&dir, 70);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'A');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'running');
                 INSERT INTO automation_run_def (id, run_id, name, prompt) VALUES (1, 1, 'one', 'p');
                 INSERT INTO automation_run_step (id, run_id, run_def_id, seq, report, status) VALUES
                     (1, 1, 1, 1, 'did it', 'done');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        let withheld: bool = engine
            .conn()
            .query_row("SELECT report_withheld FROM automation_run_step WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert!(!withheld);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v77 in full, on the store shape v76 left behind: a run with nowhere to keep what it was handed.
    /// It comes out handed nothing, and a file can then hang off it — the `CHECK` admits the new kind.
    #[test]
    fn a_run_already_written_was_handed_nothing_and_a_file_can_hang_off_one() {
        let dir = scratch("run-handed");
        let engine = store_at(&dir, 76);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'A');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'running');",
            )
            .unwrap();

        // Stop at v77: v80 takes the column away again, once nothing read it (`AMB-D-981`).
        let through_v77 = STEPS.iter().position(|s| s.to == 77).expect("v77 is in the chain") + 1;
        run(&engine, &dir, &STEPS[..through_v77], &mut crate::progress::ignore).unwrap();

        let handed: Option<String> = engine
            .conn()
            .query_row("SELECT handed FROM automation_run WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(handed, None);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO attachment (id, target_type, target_id, kind, url, order_key)
                 VALUES (1, 'automation_run', 1, 'url', 'https://example.com', 'a0');",
            )
            .expect("the widened CHECK admits a file on a run");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v81 in full, on the store shape v80 left behind: the built-ins that take and file a task, placed
    /// and run, with the old words in the note, the choices, the answer and the run's copy — beside a
    /// person's action that says the same, and a built-in whose note a person rewrote. The built-ins' rows
    /// say the new words; the person's words stay theirs.
    #[test]
    fn run_and_ready_are_said_in_the_screens_words_on_the_builtins_alone() {
        const TAKE_WAS: &str = "絞り込みに合う未着手で ready のタスクを並び順どおりに探し、先頭から予約して進行中にする";
        const TAKE_NOW: &str = "絞り込みに合い、着手できる未着手のタスクを並び順どおりに探し、先頭から予約して進行中にする";
        const MAKE_WAS: &str =
            "受け取ったタイトルと本文で、タスクを1件起票する。設定で、起票と同時に進行中にし、この run で扱える";
        const MAKE_NOW: &str =
            "受け取ったタイトルと本文で、タスクを1件起票する。設定で、起票と同時に進行中にし、この実行で扱える";
        const WAS: &str = "この run が扱っているタスク";
        const NOW: &str = "この実行が扱っているタスク";
        let dir = scratch("builtin-run-ready-words");
        let engine = store_at(&dir, 80);
        engine
            .conn()
            .execute_batch(&format!(
                r#"INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation_action (id, name, note, builtin) VALUES
                     (1, 'タスクを起票する', '{MAKE_WAS}', 'make_task'),
                     (2, 'mine', '{MAKE_WAS}', NULL),
                     (3, 'タスクに着手する', '{TAKE_WAS}', 'take_task'),
                     (4, 'タスクに着手する', 'my own note', 'take_task');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'A');
                 INSERT INTO automation_placement (id, automation_id, action_id) VALUES (1, 1, 1), (2, 1, 2);
                 INSERT INTO automation_cfg (id, owner_kind, owner_id, name, kind, options, value) VALUES
                     (1, 'action', 1, '依存させる相手', 'choice', '["なし","{WAS}"]', NULL),
                     (2, 'placement', 1, '依存させる相手', 'choice', NULL, '"{WAS}"'),
                     (3, 'action', 2, '依存させる相手', 'choice', '["{WAS}"]', NULL),
                     (4, 'placement', 2, '依存させる相手', 'choice', NULL, '"{WAS}"');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'completed');
                 INSERT INTO automation_run_def (id, run_id, name, prompt, builtin, cfg) VALUES
                     (1, 1, 'タスクを起票する', NULL, 'make_task',
                      '[{{"name":"依存させる相手","kind":"choice","required":false,"options":"[\"なし\",\"{WAS}\"]","value":"\"{WAS}\""}}]'),
                     (2, 1, 'mine', 'p', NULL, '[{{"name":"依存させる相手","value":"\"{WAS}\""}}]');"#
            ))
            .unwrap();

        run(&engine, &dir, steps_through(81), &mut crate::progress::ignore).unwrap();

        let conn = engine.conn();
        let note = |id: i64| -> String {
            conn.query_row("SELECT note FROM automation_action WHERE id = ?1", [id], |r| r.get(0)).unwrap()
        };
        let cfg = |id: i64| -> String {
            conn.query_row(
                "SELECT COALESCE(options, '') || COALESCE(value, '') FROM automation_cfg WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
        };
        let copy = |id: i64| -> String {
            conn.query_row("SELECT cfg FROM automation_run_def WHERE id = ?1", [id], |r| r.get(0)).unwrap()
        };
        assert_eq!(note(1), MAKE_NOW, "the filing built-in's note");
        assert_eq!(note(3), TAKE_NOW, "the taking built-in's note");
        assert_eq!(note(2), MAKE_WAS, "a person's action keeps its note");
        assert_eq!(note(4), "my own note", "a note a person rewrote is theirs");
        for (what, text) in [("the choices", cfg(1)), ("the answer", cfg(2)), ("the run's copy", copy(1))] {
            assert!(text.contains(NOW) && !text.contains(WAS), "{what} on the built-in: {text}");
        }
        for (what, text) in [("the choices", cfg(3)), ("the answer", cfg(4)), ("the run's copy", copy(2))] {
            assert!(text.contains(WAS) && !text.contains(NOW), "{what} on a person's action: {text}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v73 in full, on the store shape v72 left behind: the built-in that takes a task, placed and run,
    /// with its old word in the choices, in the answer and in the run's copy — and a person's action that
    /// offers the same word. The built-in's rows say the new word; the person's still say theirs.
    #[test]
    fn the_choice_that_goes_on_is_called_by_its_way_out_on_the_builtin_alone() {
        const WAS: &str = "待たずに終了条件「着手できるタスクが無い」へ進む";
        const NOW: &str = "待たずに出口「着手できるタスクが無い」へ進む";
        let dir = scratch("builtin-take-go-on");
        let engine = store_at(&dir, 72);
        engine
            .conn()
            .execute_batch(&format!(
                r#"INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation_action (id, name, builtin) VALUES (1, 'タスクに着手する', 'take_task'), (2, 'mine', NULL);
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'A');
                 INSERT INTO automation_placement (id, automation_id, action_id) VALUES (1, 1, 1), (2, 1, 2);
                 INSERT INTO automation_cfg (id, owner_kind, owner_id, name, kind, options, value) VALUES
                     (1, 'action', 1, '着手できるタスクが無いとき', 'choice', '["{WAS}","着手できるタスクが出るまで待つ"]', NULL),
                     (2, 'placement', 1, '着手できるタスクが無いとき', 'choice', NULL, '"{WAS}"'),
                     (3, 'action', 2, '着手できるタスクが無いとき', 'choice', '["{WAS}"]', NULL),
                     (4, 'placement', 2, '着手できるタスクが無いとき', 'choice', NULL, '"{WAS}"');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'completed');
                 INSERT INTO automation_run_def (id, run_id, name, prompt, builtin, cfg) VALUES
                     (1, 1, 'タスクに着手する', NULL, 'take_task',
                      '[{{"name":"着手できるタスクが無いとき","kind":"choice","required":false,"options":"[\"{WAS}\"]","value":"\"{WAS}\""}}]'),
                     (2, 1, 'mine', 'p', NULL, '[{{"name":"着手できるタスクが無いとき","value":"\"{WAS}\""}}]');"#
            ))
            .unwrap();

        run(&engine, &dir, steps_through(73), &mut crate::progress::ignore).unwrap();

        let conn = engine.conn();
        let cfg = |id: i64| -> String {
            conn.query_row(
                "SELECT COALESCE(options, '') || COALESCE(value, '') FROM automation_cfg WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
        };
        let copy = |id: i64| -> String {
            conn.query_row("SELECT cfg FROM automation_run_def WHERE id = ?1", [id], |r| r.get(0)).unwrap()
        };
        for (what, text) in [("the choices", cfg(1)), ("the answer", cfg(2)), ("the run's copy", copy(1))] {
            assert!(text.contains(NOW) && !text.contains(WAS), "{what} on the built-in: {text}");
        }
        for (what, text) in [("the choices", cfg(3)), ("the answer", cfg(4)), ("the run's copy", copy(2))] {
            assert!(text.contains(WAS) && !text.contains(NOW), "{what} on a person's action: {text}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v72 in full, on the store shape v71 left behind: one switch for the task. Each of the three it
    /// becomes takes its value, on the library step and a run's copy alike, so a step turned off is
    /// handed none of the three and a step left on is handed all of them.
    #[test]
    fn the_switch_for_the_task_splits_into_three_that_each_keep_its_value() {
        let dir = scratch("step-split-show-task");
        let engine = store_at(&dir, 71);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO automation_action (id, name) VALUES (1, 'a');
                 INSERT INTO automation_action_step (id, action_id, name, prompt, show_task) VALUES
                     (1, 1, 'one', 'p', 1),
                     (2, 1, 'two', 'p', 0);",
            )
            .unwrap();

        run(&engine, &dir, steps_through(72), &mut crate::progress::ignore).unwrap();

        let conn = engine.conn();
        let mut stmt = conn
            .prepare("SELECT id, show_notes, show_decisions, show_comments FROM automation_action_step ORDER BY id")
            .unwrap();
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?, r.get::<_, bool>(2)?, r.get::<_, bool>(3)?)))
            .unwrap();
        assert_eq!(
            rows.filter_map(|r| r.ok()).collect::<Vec<_>>(),
            vec![(1, true, true, true), (2, false, false, false)]
        );
        drop(stmt);
        for table in ["automation_action_step", "automation_run_def"] {
            let names: Vec<String> = {
                let mut stmt = conn.prepare("SELECT name FROM pragma_table_info(?1)").unwrap();
                let rows = stmt.query_map([table], |r| r.get::<_, String>(0)).unwrap();
                rows.filter_map(|r| r.ok()).collect()
            };
            for column in ["show_notes", "show_decisions", "show_comments"] {
                assert!(names.iter().any(|n| n == column), "{table} carries {column}: {names:?}");
            }
            assert!(!names.iter().any(|n| n == "show_task"), "{table} no longer carries show_task: {names:?}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v70 in full, on the store shape v69 left behind: steps with no switch for the task. Every step
    /// already written arrives with it on — the product default, and what a step never asked reads as —
    /// rather than at the `0` the declaration carries as its not-yet-written sentinel.
    #[test]
    fn every_step_already_written_is_handed_its_task() {
        let dir = scratch("step-show-task");
        let engine = store_at(&dir, 69);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO automation_action (id, name) VALUES (1, 'a');
                 INSERT INTO automation_action_step (id, action_id, name, prompt, show_history) VALUES
                     (1, 1, 'one', 'p', 1),
                     (2, 1, 'two', 'p', 0);",
            )
            .unwrap();

        run(&engine, &dir, steps_through(70), &mut crate::progress::ignore).unwrap();

        let conn = engine.conn();
        let mut stmt = conn.prepare("SELECT id, show_task FROM automation_action_step ORDER BY id").unwrap();
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?))).unwrap();
        assert_eq!(rows.filter_map(|r| r.ok()).collect::<Vec<_>>(), vec![(1, true), (2, true)]);
        drop(stmt);
        let on_the_copy: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('automation_run_def') WHERE name = 'show_task'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(on_the_copy, 1, "a run's copy carries the switch too");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v67 in full, on the store shape v66 left behind: task comments with no intent column. Seeded from
    /// `created_at`, and NULL rather than the `''` a row caught mid-create carries — without the seed every
    /// comment in the backlog would be undatable, and a holder closing a task would be shown none of them.
    #[test]
    fn the_task_comment_is_seeded_from_when_it_was_posted() {
        let dir = scratch("comment-intent-column");
        let engine = store_at(&dir, 66);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO task (id, title, status, project_id) VALUES (1, 't', 'todo', 1);
                 INSERT INTO task_comment (id, task_id, text, created_at, updated_at) VALUES
                     (1, 1, 'posted', '2026-04-05T06:07:08Z', '2026-05-01T00:00:00Z'),
                     (2, 1, 'mid-create', '', '');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        let conn = engine.conn();
        let mut stmt = conn.prepare("SELECT id, posted_at FROM task_comment ORDER BY id").unwrap();
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))).unwrap();
        assert_eq!(
            rows.filter_map(|r| r.ok()).collect::<Vec<_>>(),
            vec![(1, Some("2026-04-05T06:07:08Z".to_string())), (2, None)],
            "a comment is seeded at the instant it was posted, not when it was last edited, and `''` is no instant"
        );
        drop(stmt);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v8 in full, on the store shape v7 left behind: decision edges with no intent column. The seed is the
    /// same shape as v7's — `created_at`, the instant the edge was drawn, and NULL rather than the `''` a
    /// row caught mid-create carries — because without it a supersession drawn before this ran has no
    /// instant at all, and the reopen axis would flag every superseded premise in the backlog at once.
    #[test]
    fn the_decision_edge_is_seeded_from_when_it_was_drawn() {
        let dir = scratch("edge-intent-column");
        let engine = store_at(&dir, 7);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO decision (id, project_id, title, body, status, created_at, updated_at) VALUES
                     (1, 1, 'old', '', 'accepted', '2025-10-01T00:00:00Z', '2025-10-01T00:00:00Z'),
                     (2, 1, 'new', '', 'accepted', '2025-10-01T00:00:00Z', '2025-10-01T00:00:00Z');
                 INSERT INTO decision_edge (id, decision_id, target_decision_id, kind, created_at, updated_at)
                 VALUES (1, 2, 1, 'supersedes', '2026-04-05T06:07:08Z', '2026-04-05T06:07:08Z'),
                        (2, 1, 2, 'builds_on',  '',                    '');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        let conn = engine.conn();
        let mut stmt = conn.prepare("SELECT id, drawn_at FROM decision_edge ORDER BY id").unwrap();
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))).unwrap();
        assert_eq!(
            rows.filter_map(|r| r.ok()).collect::<Vec<_>>(),
            vec![(1, Some("2026-04-05T06:07:08Z".to_string())), (2, None)],
            "an edge is seeded at the instant it was drawn, and `''` is no instant"
        );
        drop(stmt);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_sql_step_runs_and_stamps_the_version_it_carries_the_store_to() {
        let dir = scratch("sql");
        let engine = baseline_store(&dir);

        let run = run(&engine, &dir, ADD_COLUMN, &mut crate::progress::ignore).unwrap();

        assert_eq!(run, Run { from: 2, to: 3, applied: vec!["add store_meta_note"] });
        assert_eq!(engine.format_version().unwrap(), 3);
        engine.conn().execute("INSERT INTO store_meta_note (note) VALUES ('x')", []).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A step is not necessarily SQL: this one touches the store directory *and* the DB, and both land
    /// with the version.
    #[test]
    fn a_custom_step_may_touch_the_store_directory() {
        const MIXED: &[Step] = &[Step {
            to: 3,
            name: "move a blob and record it",
            apply: Apply::Custom(|ctx| {
                std::fs::write(ctx.base_dir.join("blob-moved"), b"x")?;
                ctx.tx.execute(
                    "INSERT INTO store_meta (key, value) VALUES ('blob_layout', '2')",
                    [],
                )?;
                Ok(())
            }),
        }];

        let dir = scratch("custom");
        let engine = baseline_store(&dir);

        let run = run(&engine, &dir, MIXED, &mut crate::progress::ignore).unwrap();

        assert_eq!(run.to, 3);
        assert!(dir.join("blob-moved").is_file(), "the step's file half landed");
        assert_eq!(engine.get_meta("blob_layout").unwrap().as_deref(), Some("2"));
        assert_eq!(engine.format_version().unwrap(), 3);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A step after the last one, rewriting every task's title — what a migration that touches the rows the
    /// Viewer is sent looks like to the feed.
    const RETITLE: &[Step] = &[Step {
        to: LATEST_VERSION + 1,
        name: "retitle every task",
        apply: Apply::Sql("UPDATE task SET title = title || '!';"),
    }];

    /// A store at the latest version holding one project and `tasks` tasks, numbered from 1.
    fn store_with_tasks(dir: &Path, tasks: i64) -> StoreEngine {
        let engine = store_at(dir, LATEST_VERSION);
        engine
            .conn()
            .execute_batch(&format!(
                "BEGIN;
                 INSERT INTO project (id, name) VALUES (1, 'A');
                 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {tasks})
                 INSERT INTO task (id, title, project_id) SELECT i, 't' || i, 1 FROM n;
                 COMMIT;"
            ))
            .unwrap();
        engine
    }

    /// What the feed holds past `cursor`, one page of `limit`.
    fn feed_after(engine: &StoreEngine, cursor: i64, limit: i64) -> (Vec<(String, i64, String)>, bool) {
        match crate::store_engine::read::changes_since(engine.conn(), cursor, limit, None).unwrap() {
            crate::store_engine::read::FeedSlice::Changes { rows, more } => {
                (rows.into_iter().map(|r| (r.dataset, r.row_id, r.op)).collect(), more)
            }
            crate::store_engine::read::FeedSlice::Gap => panic!("the feed answered a gap past {cursor}"),
        }
    }

    /// **The rows a step rewrites go on the change feed, and only those.** Each once and with no window,
    /// the way a write that declared no project puts them there; the version stamp and the rows written
    /// before the step began are not the step's.
    #[test]
    fn a_step_writes_the_rows_it_rewrote_to_the_change_feed() {
        let dir = scratch("feed-rewrites");
        let engine = store_with_tasks(&dir, 2);
        let before = crate::store_engine::read::change_feed_head(engine.conn()).unwrap();

        run(&engine, &dir, RETITLE, &mut crate::progress::ignore).unwrap();

        let (rows, more) = feed_after(&engine, before, 500);
        assert_eq!(
            rows,
            [("task".to_string(), 1, "update".to_string()), ("task".to_string(), 2, "update".to_string())],
            "the two retitled tasks and nothing else",
        );
        assert!(!more);
        let windowed: i64 = engine
            .conn()
            .query_row("SELECT COUNT(*) FROM change_feed WHERE id > ?1 AND project IS NOT NULL", [before], |r| r.get(0))
            .unwrap();
        assert_eq!(windowed, 0, "a step declares no project");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **The desktop does not read them at startup.** The migration runs before the screen opens the
    /// store, and the screen takes its cursor at the feed's head before it reads the store whole
    /// (`takeChangeCursor`), so what the step wrote is behind it.
    #[test]
    fn a_reader_that_takes_its_cursor_after_the_migration_reads_nothing_of_it() {
        let dir = scratch("feed-rewrites-startup");
        let engine = store_with_tasks(&dir, 2);

        run(&engine, &dir, RETITLE, &mut crate::progress::ignore).unwrap();

        let head = crate::store_engine::read::change_feed_head(engine.conn()).unwrap();
        assert_eq!(feed_after(&engine, head, 500), (vec![], false));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **A desktop left open while a newer CLI migrates the store re-reads what moved.** The file is not
    /// swapped — the step runs in place and only `data_version` moves — so the screen drains the feed
    /// from the cursor it already held (`drainChanges`) and is handed the retitled tasks.
    #[test]
    fn a_reader_that_held_its_cursor_through_the_migration_is_handed_the_rows_it_rewrote() {
        let dir = scratch("feed-rewrites-open");
        let engine = store_with_tasks(&dir, 2);
        let held = crate::store_engine::read::change_feed_head(engine.conn()).unwrap();

        run(&engine, &dir, RETITLE, &mut crate::progress::ignore).unwrap();

        let (rows, _) = feed_after(&engine, held, 500);
        let tasks: Vec<i64> = rows.iter().filter(|(d, _, _)| d == "task").map(|(_, id, _)| *id).collect();
        assert_eq!(tasks, [1, 2]);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **Past ten thousand rows the desktop re-reads the store whole.** The screen drains at most twenty
    /// pages of five hundred (`MAX_PAGES` × `CHANGES_PAGE`) and calls anything still waiting a gap; a step
    /// that rewrote more rows than that leaves the twentieth page still saying there is more.
    #[test]
    fn a_step_that_rewrote_more_than_a_drain_reads_leaves_more_after_twenty_pages() {
        let dir = scratch("feed-rewrites-many");
        let engine = store_with_tasks(&dir, 10_001);
        let mut cursor = crate::store_engine::read::change_feed_head(engine.conn()).unwrap();

        run(&engine, &dir, RETITLE, &mut crate::progress::ignore).unwrap();

        let mut read = 0;
        let mut more = true;
        for _ in 0..20 {
            let crate::store_engine::read::FeedSlice::Changes { rows, more: m } =
                crate::store_engine::read::changes_since(engine.conn(), cursor, 500, None).unwrap()
            else {
                panic!("the feed answered a gap past {cursor}")
            };
            read += rows.len();
            more = m;
            cursor = rows.last().map_or(cursor, |r| r.id);
        }
        assert_eq!(read, 10_000);
        assert!(more, "the 10,001st rewrite is still waiting after twenty pages");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **v23 says how far the feed is unattributable, instead of leaving a silent hole.** The rows a
    /// store already carries name no window and cannot be given one — the ones a deletion named are gone —
    /// so the step records where stamping begins, and a window whose cursor is below that is told its
    /// cursor is gone rather than handed a page with holes in it.
    #[test]
    fn the_step_that_stamps_the_feed_says_where_the_unattributable_rows_end() {
        let dir = scratch("feed-windows-from");
        let engine = store_at(&dir, 22);
        for row in 1..=3 {
            engine
                .conn()
                .execute(
                    "INSERT INTO change_feed (id, dataset, row_id, op) VALUES (?1, 'task', ?1, 'insert')",
                    [row],
                )
                .unwrap();
        }

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(
            engine.get_meta(crate::store_engine::engine::META_FEED_WINDOWS_FROM).unwrap().as_deref(),
            Some("3"),
            "the three rows that predate the column are declared unattributable",
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **v33 rewrites the feed rows the old dataset name left behind.** The registry now carries one word
    /// for the key and the table alike (`AMB-D-807`), so a row still saying `dependency` names a dataset
    /// `sync records` no longer answers to — the very mismatch the fold exists to end.
    #[test]
    fn the_step_that_folds_the_dataset_name_rewrites_the_feed_rows_that_predate_it() {
        let dir = scratch("feed-dataset-fold");
        let engine = store_at(&dir, 32);
        for (id, dataset) in [(1, "dependency"), (2, "task"), (3, "dependency")] {
            engine
                .conn()
                .execute(
                    "INSERT INTO change_feed (id, dataset, row_id, op) VALUES (?1, ?2, ?1, 'insert')",
                    rusqlite::params![id, dataset],
                )
                .unwrap();
        }

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        let named: Vec<String> = engine
            .conn()
            .prepare("SELECT dataset FROM change_feed WHERE id <= 3 ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            named,
            ["task_dependency", "task", "task_dependency"],
            "the edges are renamed and nothing else is touched",
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A store with an empty feed has nothing unattributable, so the step leaves no watermark at all —
    /// which reads as `0` and lets a carrier start from the beginning without being told of a gap that
    /// does not exist.
    #[test]
    fn the_step_leaves_no_watermark_on_a_store_whose_feed_is_empty() {
        let dir = scratch("feed-windows-none");
        let engine = store_at(&dir, 22);

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.get_meta(crate::store_engine::engine::META_FEED_WINDOWS_FROM).unwrap(), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A failing step takes its own transaction down with it — and leaves the store stamped at the last
    /// step that committed, so a re-run resumes rather than replays.
    #[test]
    fn a_failing_step_rolls_itself_back_and_the_store_resumes_at_the_last_one_that_committed() {
        const CHAIN: &[Step] = &[
            Step {
                to: 3,
                name: "add store_meta_note",
                apply: Apply::Sql("CREATE TABLE store_meta_note (note TEXT NOT NULL);"),
            },
            Step {
                to: 4,
                name: "half-write, then fail",
                apply: Apply::Custom(|ctx| {
                    ctx.tx.execute("INSERT INTO store_meta_note (note) VALUES ('half')", [])?;
                    // The table does not exist: this is the step failing partway through.
                    ctx.tx.execute("INSERT INTO no_such_table (x) VALUES (1)", [])?;
                    Ok(())
                }),
            },
        ];

        let dir = scratch("fail");
        let engine = baseline_store(&dir);

        assert!(run(&engine, &dir, CHAIN, &mut crate::progress::ignore).is_err());

        assert_eq!(engine.format_version().unwrap(), 3, "step 3 committed, step 4 did not");
        let notes: i64 = engine
            .conn()
            .query_row("SELECT COUNT(*) FROM store_meta_note", [], |r| r.get(0))
            .unwrap();
        assert_eq!(notes, 0, "the failing step's half-write is rolled back");

        // Resuming: step 3 does not run again (it would fail — the table is already there).
        let resumed = run(&engine, &dir, ADD_COLUMN, &mut crate::progress::ignore).unwrap();
        assert!(!resumed.migrated());
        std::fs::remove_dir_all(&dir).ok();
    }

    const TWO_STEPS: &[Step] = &[
        Step { to: 3, name: "one", apply: Apply::Sql("CREATE TABLE one (x TEXT);") },
        Step { to: 4, name: "two", apply: Apply::Sql("CREATE TABLE two (x TEXT);") },
    ];

    /// A long chain is not a silent one: each step reports itself at its boundary, counted against
    /// the steps that were pending — which is all a surface needs to draw a bar that moves.
    #[test]
    fn every_step_ticks_at_its_boundary() {
        let dir = scratch("ticks");
        let engine = baseline_store(&dir);

        let mut ticks = Vec::new();
        run(&engine, &dir, TWO_STEPS, &mut |p: &Progress| {
            ticks.push((p.phase, p.done, p.total));
            ControlFlow::Continue(())
        })
        .unwrap();

        assert_eq!(ticks, vec![(Phase::Migrating, 0, Some(2)), (Phase::Migrating, 1, Some(2))]);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The chain is not a cancellation point: a sink that asks to stop is heard and ignored, because the
    /// store it would leave behind is one this build cannot open.
    #[test]
    fn a_cancel_from_the_sink_does_not_stop_the_chain() {
        let dir = scratch("no-cancel");
        let engine = baseline_store(&dir);

        let run = run(&engine, &dir, TWO_STEPS, &mut |_: &Progress| ControlFlow::Break(())).unwrap();

        assert_eq!(run.applied, vec!["one", "two"]);
        assert_eq!(engine.format_version().unwrap(), 4);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_store_ahead_of_this_build_has_nothing_pending_here() {
        assert!(pending(9, ADD_COLUMN).is_empty());
        assert_eq!(pending(2, ADD_COLUMN).len(), 1);
    }

    #[test]
    fn a_malformed_chain_is_caught() {
        const BACKWARDS: &[Step] =
            &[Step { to: 4, name: "b", apply: Apply::Sql("") }, Step { to: 3, name: "a", apply: Apply::Sql("") }];
        const BELOW_BASELINE: &[Step] = &[Step { to: 1, name: "old", apply: Apply::Sql("") }];

        assert!(!is_well_formed(BACKWARDS));
        assert!(!is_well_formed(BELOW_BASELINE));
        assert!(is_well_formed(ADD_COLUMN));
    }

    /// **The index-filling steps on every shape the chain starts from.** The word index is created by
    /// genesis, so an older store gets the tables at open — and empty. A record written before the
    /// upgrade is only in the index because a step put it there, and without that step it would be a
    /// task nobody can find by its own title, on exactly the stores nobody's tests are run against
    /// (`AMB-D-450`).
    ///
    /// Both a long term and a short one, since they take different paths to the same copy: seeding one
    /// and not the other would leave half the question unasked. And both an old face and one a later
    /// step widened the index onto — a face added without a step of its own is the same silent hole.
    #[test]
    fn the_word_index_is_filled_in_for_records_that_predate_it() {
        // The newest version whose step fills the index, named literally: this is a question about
        // *those* steps, and a store born at or after the last of them already writes its copies
        // through the field-write funnel.
        const WORD_INDEX_VERSION: i64 = 18;
        for born in OLDEST_FROZEN_VERSION..WORD_INDEX_VERSION {
            let dir = scratch(&format!("word-index-v{born}"));
            let engine = store_at(&dir, born);
            // Written straight into the tables, as a build of that age wrote them: the index did not
            // exist then, so nothing about these rows can have reached it.
            engine
                .conn()
                .execute("INSERT INTO task (id, title, notes) VALUES (1, ?1, '')", ["全文検索の索引"])
                .unwrap();
            engine
                .conn()
                .execute(
                    "INSERT INTO attachment (id, target_type, target_id, kind, filename) \
                       VALUES (1, 'task', 1, 'blob', ?1)",
                    ["計測ログ.md"],
                )
                .unwrap();
            let found = |term: &str| -> bool {
                use crate::store_engine::{schema::col, search, sql::Expr};
                const SD: col::search_doc::Cols = col::search_doc::of("sd");
                let pred = search::term_pred(SD, &search::normalize(term));
                let sql = format!(
                    "SELECT EXISTS(SELECT 1 FROM search_doc sd WHERE {} = 1 AND {})",
                    SD.owner_id.to_sql(),
                    pred.sql(),
                );
                engine
                    .conn()
                    .query_row(&sql, rusqlite::params_from_iter(pred.params()), |r| r.get::<_, bool>(0))
                    .unwrap()
            };
            assert!(!found("全文検索"), "v{born}: nothing is in the index before the chain runs");

            run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

            assert!(found("全文検索"), "v{born}: a long term reaches the record the step indexed");
            assert!(found("検索"), "v{born}: and so does a short one, by the scan path");
            assert!(found("計測ログ"), "v{born}: and so does a face a later step widened the index onto");
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    /// **v19** (`AMB-D-531`): a folder recorded as a project's main directory arrives in the set of bound
    /// folders, and the table that held it is gone. The fold is what keeps a folder bound to its project
    /// across the upgrade — dropping the table without it would unbind whatever lived only there.
    #[test]
    fn the_main_folder_of_a_binding_lands_in_the_set_and_its_table_goes() {
        // The last version that still had the table, named literally: the question is about that step.
        const MAIN_FOLDER_VERSION: i64 = 18;
        for born in OLDEST_FROZEN_VERSION..MAIN_FOLDER_VERSION {
            let dir = scratch(&format!("binding-fold-v{born}"));
            let engine = store_at(&dir, born);
            engine
                .conn()
                .execute_batch(
                    // A build of that age wrote both tables: one folder recorded on each side, and one
                    // recorded on both.
                    "INSERT INTO binding_path (project_id, dir) VALUES (1, '/work/main'), (2, '/work/both');
                     INSERT INTO binding_project_dir (project_id, dir) VALUES (1, '/work/extra'), (2, '/work/both');",
                )
                .unwrap();

            run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

            let dirs: Vec<(i64, String)> = {
                let conn = engine.conn();
                let mut stmt = conn
                    .prepare("SELECT project_id, dir FROM binding_project_dir ORDER BY project_id, dir")
                    .unwrap();
                let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
                rows.filter_map(|r| r.ok()).collect()
            };
            assert_eq!(
                dirs,
                vec![
                    (1, "/work/extra".to_string()),
                    (1, "/work/main".to_string()),
                    (2, "/work/both".to_string()),
                ],
                "v{born}: the main folder joins the set, and a folder that was in both collapses to one row",
            );
            assert!(
                !engine
                    .conn()
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'binding_path')",
                        [],
                        |r| r.get::<_, bool>(0),
                    )
                    .unwrap(),
                "v{born}: the table the main folder lived in is gone",
            );
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    /// **v25** (`AMB-D-648`): every folder a store already had bound comes out of the chain carrying an id
    /// something else can point at, with the pairs themselves untouched — the folders are what the store
    /// holds, and a rebuild that lost one would unbind a folder to gain a key.
    ///
    /// The numbering is the set's own ascending order and not the order the rows happen to sit in, so two
    /// machines upgrading the same index arrive at the same ids. What the pair keeps is its uniqueness, now
    /// as a `UNIQUE` rather than the key; what the id gains is retirement, so a folder unbound does not
    /// hand its number to the next one bound.
    /// **v30 on every shape the chain starts from** (`AMB-D-735`). A store born at any frozen version
    /// comes out of the chain with a slug on every axis and every value, with both pairs held unique, and
    /// with the classification it carried still attached — which is the part the rebuild puts at risk,
    /// since the assignments have to leave their table and come back.
    #[test]
    fn the_chain_slugs_the_dimension_model_and_keeps_each_unique() {
        // The last version before the column: a store born at v30 is handed it by genesis with nothing
        // to migrate.
        const SLUGLESS_DIMENSION_VERSION: i64 = 29;
        for born in OLDEST_FROZEN_VERSION..=SLUGLESS_DIMENSION_VERSION {
            let dir = scratch(&format!("dimension-slug-v{born}"));
            let engine = store_at(&dir, born);
            engine
                .conn()
                .execute_batch(
                    "INSERT INTO project (id, name) VALUES (1, 'P'), (2, 'Q');
                     INSERT INTO task (id, title) VALUES (1, 'T');
                     INSERT INTO dimension (id, project_id, name) \
                       VALUES (1, 1, 'フェーズ'), (2, 1, '製品'), (3, 2, 'フェーズ');
                     INSERT INTO dimension_value (id, dimension_id, name) \
                       VALUES (1, 1, '運用第2期'), (2, 1, '運用第1期'), (3, 2, 'Amenbo本体');
                     INSERT INTO task_dimension_value (id, task_id, dimension_id, value_id) \
                       VALUES (1, 1, 1, 1);
                     -- A number issued and then given up: the mark it left must not be handed on.
                     INSERT INTO dimension (id, project_id, name) VALUES (9, 1, 'gone');
                     DELETE FROM dimension WHERE id = 9;",
                )
                .unwrap();

            run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

            let slugs = |sql: &str| -> Vec<(i64, String)> {
                let conn = engine.conn();
                let mut stmt = conn.prepare(sql).unwrap();
                let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
                rows.filter_map(|r| r.ok()).collect()
            };
            assert_eq!(
                slugs("SELECT id, slug FROM dimension ORDER BY id"),
                vec![(1, "d1".to_string()), (2, "d2".to_string()), (3, "d3".to_string())],
                "v{born}: every axis is backfilled from its id, name or no name",
            );
            assert_eq!(
                slugs("SELECT id, slug FROM dimension_value ORDER BY id"),
                vec![(1, "v1".to_string()), (2, "v2".to_string()), (3, "v3".to_string())],
                "v{born}: every value is backfilled from its id",
            );
            let assignments: Vec<(i64, i64, i64, i64)> = {
                let conn = engine.conn();
                let mut stmt = conn
                    .prepare("SELECT id, task_id, dimension_id, value_id FROM task_dimension_value")
                    .unwrap();
                let rows = stmt
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                    .unwrap();
                rows.filter_map(|r| r.ok()).collect()
            };
            assert_eq!(
                assignments,
                vec![(1, 1, 1, 1)],
                "v{born}: the classification comes back exactly as it left — the rebuild moves the \
                 assignments out of the way and must put every one of them back",
            );
            assert!(
                engine
                    .conn()
                    .execute("UPDATE dimension SET slug = 'd2' WHERE id = 1", [])
                    .is_err(),
                "v{born}: two axes of one project cannot answer to the same slug",
            );
            engine
                .conn()
                .execute("UPDATE dimension SET slug = 'd1' WHERE id = 3", [])
                .expect("the same slug in another project is another slug");
            assert!(
                engine
                    .conn()
                    .execute("UPDATE dimension_value SET slug = 'v2' WHERE id = 1", [])
                    .is_err(),
                "v{born}: two values of one axis cannot answer to the same slug",
            );
            engine
                .conn()
                .execute("UPDATE dimension_value SET slug = 'v1' WHERE id = 3", [])
                .expect("the same slug on another axis is another slug");
            engine
                .conn()
                .execute("INSERT INTO dimension (project_id, name) VALUES (1, 'next')", [])
                .unwrap();
            assert_eq!(
                slugs("SELECT id, name FROM dimension WHERE name = 'next'"),
                vec![(10, "next".to_string())],
                "v{born}: the number a deleted axis held is still retired — the rebuild carried the \
                 high-water mark across",
            );
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    /// **v53 folds a two-layer definition into three** (`AMB-D-949`).
    ///
    /// The store is written in v50's shape — a library action carrying a prompt, one step running it and
    /// one step carrying a prompt of its own — and comes out with every step a placement, every prompt
    /// an action holding one step, and the picture drawn between placements instead of steps.
    #[test]
    fn the_chain_folds_the_automation_into_three_layers() {
        // The versions whose automation tables are the two-layer shape, named literally: a store born
        // below v50 is handed today's registry by genesis and arrives already folded.
        for born in 50..=52 {
            let dir = scratch(&format!("three-layers-v{born}"));
            let engine = store_at(&dir, born);
            engine
                .conn()
                .execute_batch(
                    "INSERT INTO project (id, name, notes, order_key, created_at, updated_at) \
                       VALUES (1, 'amenbo', '', 'a0', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');
                     INSERT INTO automation_action (id, project_id, name, prompt, order_key, created_at, updated_at) \
                       VALUES (7, 1, '点検する', 'look at it', 'a0', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');
                     INSERT INTO automation (id, project_id, name, notes, preamble, archived, order_key, created_at, updated_at) \
                       VALUES (3, 1, '1件やりきる', '', '', 0, 'a0', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');
                     INSERT INTO automation_step (id, automation_id, name, action_id, prompt, agent, model, interactive, work_dir_ref, report_to_task, show_history, order_key, created_at, updated_at) \
                       VALUES (11, 3, '取る', NULL, 'take one', 'claude', NULL, 0, NULL, 0, 1, 'a0', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');
                     INSERT INTO automation_step (id, automation_id, name, action_id, prompt, agent, model, interactive, work_dir_ref, report_to_task, show_history, order_key, created_at, updated_at) \
                       VALUES (12, 3, '点検', 7, NULL, 'codex-cli', 'gpt', 0, NULL, 0, 1, 'a1', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');
                     UPDATE automation SET entry_step_id = 11 WHERE id = 3;
                     INSERT INTO automation_exit (id, owner_kind, owner_id, name, order_key, created_at, updated_at) \
                       VALUES (21, 'step', 11, NULL, 'a0', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');
                     INSERT INTO automation_exit (id, owner_kind, owner_id, name, order_key, created_at, updated_at) \
                       VALUES (22, 'action', 7, NULL, 'a0', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');
                     INSERT INTO automation_port (id, owner_kind, owner_id, direction, name, kind, required, order_key, created_at, updated_at) \
                       VALUES (31, 'exit', 21, 'out', 'タスク', 'task_take', 1, 'a0', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');
                     INSERT INTO automation_cfg (id, owner_kind, owner_id, name, kind, required, options, value, order_key, created_at, updated_at) \
                       VALUES (41, 'action', 7, 'どこまで', 'text', 0, NULL, NULL, 'a0', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');
                     INSERT INTO automation_cfg (id, owner_kind, owner_id, name, kind, required, options, value, order_key, created_at, updated_at) \
                       VALUES (42, 'step', 12, 'どこまで', 'text', 0, NULL, '\"全部\"', 'a0', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');
                     INSERT INTO automation_cfg (id, owner_kind, owner_id, name, kind, required, options, value, order_key, created_at, updated_at) \
                       VALUES (43, 'step', 11, '作業フォルダ', 'folder', 1, NULL, '\"~/work\"', 'a1', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');
                     INSERT INTO automation_edge (id, automation_id, from_step_id, exit_name, to_step_id, ends, max_times, order_key, created_at, updated_at) \
                       VALUES (51, 3, 11, NULL, 12, 'go', 10, 'a0', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');
                     INSERT INTO automation_note (id, automation_id, name, body, order_key, created_at, updated_at) \
                       VALUES (61, 3, '運転規約', '…', 'a0', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');
                     INSERT INTO automation_step_note (id, step_id, note_id, order_key, created_at, updated_at) \
                       VALUES (71, 11, 61, 'a0', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');",
                )
                .unwrap();

            // Stop at v131: v132 takes the automation's entry and the copy's mark away.
            run(&engine, &dir, steps_through(131), &mut crate::progress::ignore).unwrap();

            let conn = engine.conn();
            let one = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
            let text = |sql: &str| -> String { conn.query_row(sql, [], |r| r.get(0)).unwrap() };

            // Every v52 step is a placement, in the order it was added.
            assert_eq!(
                one("SELECT COUNT(*) FROM automation_placement WHERE automation_id = 3"),
                2,
                "v{born}: one placement per step",
            );
            let took = one("SELECT id FROM automation_placement WHERE order_key = 'a0'");
            let looked = one("SELECT id FROM automation_placement WHERE order_key = 'a1'");
            // The step that ran the library action is that action's placement, and the prompt the
            // action used to carry is now the one step inside it.
            assert_eq!(
                one(&format!("SELECT action_id FROM automation_placement WHERE id = {looked}")),
                7,
                "v{born}: the step pointing at action 7 is a placement of it",
            );
            let inside = one("SELECT entry_step_id FROM automation_action WHERE id = 7");
            assert_eq!(
                text(&format!("SELECT prompt FROM automation_action_step WHERE id = {inside}")),
                "look at it",
            );
            assert_eq!(
                text(&format!(
                    "SELECT agent FROM automation_placement_step \
                     WHERE placement_id = {looked} AND step_id = {inside}"
                )),
                "codex-cli",
                "v{born}: the agent is chosen for the step at the spot that ran it (AMB-D-960)",
            );
            assert_eq!(one("SELECT COUNT(*) FROM automation_action_step WHERE id = 12"), 0,
                "v{born}: the row that only called an action is not a step any more");

            // The step that carried its own prompt keeps its row, inside an action written for it.
            let mine = one("SELECT action_id FROM automation_action_step WHERE id = 11");
            assert_eq!(one(&format!("SELECT entry_step_id FROM automation_action WHERE id = {mine}")), 11);
            assert_eq!(
                one(&format!("SELECT action_id FROM automation_placement WHERE id = {took}")),
                mine,
            );
            assert_eq!(text("SELECT prompt FROM automation_action_step WHERE id = 11"), "take one");
            assert_eq!(
                one(&format!(
                    "SELECT COUNT(*) FROM automation_exit WHERE owner_kind = 'action' AND owner_id = {mine}"
                )),
                1,
                "v{born}: what the step declared is mirrored onto the action a placement is wired by",
            );
            assert_eq!(
                one(&format!(
                    "SELECT COUNT(*) FROM automation_port p JOIN automation_exit x ON p.owner_id = x.id \
                     WHERE p.owner_kind = 'exit' AND x.owner_kind = 'action' AND x.owner_id = {mine} \
                       AND p.name = 'タスク'"
                )),
                1,
                "v{born}: and so is what that way out hands on",
            );

            // The entry and the picture both name placements now. What v53 did with the documents is
            // not readable here — v55 takes their tables away, and the chain runs whole
            // (the_shared_documents_and_their_leftover_table_go).
            assert_eq!(one("SELECT entry_placement_id FROM automation WHERE id = 3"), took);
            assert_eq!(text("SELECT owner_kind FROM automation_edge WHERE id = 51"), "automation");
            assert_eq!(one("SELECT owner_id FROM automation_edge WHERE id = 51"), 3);
            assert_eq!(one("SELECT from_id FROM automation_edge WHERE id = 51"), took);
            assert_eq!(one("SELECT to_id FROM automation_edge WHERE id = 51"), looked);

            // A setting was one row where the step declared it and two where the action did; both come
            // out as the one shape — the action declares, the placement answers.
            assert_eq!(text("SELECT owner_kind FROM automation_cfg WHERE id = 41"), "action");
            assert_eq!(text("SELECT owner_kind FROM automation_cfg WHERE id = 42"), "placement");
            assert_eq!(one("SELECT owner_id FROM automation_cfg WHERE id = 42"), looked);
            assert_eq!(text("SELECT owner_kind FROM automation_cfg WHERE id = 43"), "action");
            assert_eq!(
                one("SELECT COUNT(*) FROM automation_cfg WHERE id = 43 AND value IS NULL"),
                1,
                "v{born}: the half that was a declaration keeps no answer",
            );
            assert_eq!(
                one(&format!(
                    "SELECT COUNT(*) FROM automation_cfg WHERE owner_kind = 'placement' \
                       AND owner_id = {took} AND name = '作業フォルダ' AND value = '\"~/work\"'"
                )),
                1,
                "v{born}: and the answer it carried is the placement's",
            );
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    /// **v54 names the step table after the action it hangs on** (`AMB-D-949`).
    ///
    /// Two shapes answer to the old name, and the step tells them apart. A store that reached v53
    /// with steps in it is carried over whole — the rows keep their ids, what points at them still
    /// points at them, and the ledger hands a carrier a key the registry answers to. A store born
    /// below v50 holds only what v50's frozen text laid down, a two-layer table genesis never asked
    /// for, and comes out without it and on the table genesis built.
    #[test]
    fn the_step_table_takes_the_name_of_the_action_it_hangs_on() {
        let dir = scratch("step-after-its-action-v53");
        let engine = store_at(&dir, 53);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name, notes, order_key, created_at, updated_at) \
                   VALUES (1, 'amenbo', '', 'a0', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');
                 INSERT INTO automation_action (id, project_id, name, order_key, created_at, updated_at) \
                   VALUES (7, 1, '点検する', 'a0', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');
                 INSERT INTO automation_step (id, action_id, name, prompt, agent, model, interactive, work_dir_ref, report_to_task, show_history, order_key, created_at, updated_at) \
                   VALUES (11, 7, '取る', 'take one', 'claude', NULL, 0, NULL, 0, 1, 'a0', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');
                 UPDATE automation_action SET entry_step_id = 11 WHERE id = 7;
                 INSERT INTO change_feed (id, dataset, row_id, op) \
                   VALUES (91, 'automation_step', 11, 'insert');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        let conn = engine.conn();
        let one = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        let text = |sql: &str| -> String { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(
            one("SELECT COUNT(*) FROM sqlite_master \
                 WHERE type = 'table' AND name = 'automation_step'"),
            0,
            "nothing answers to the old name afterwards",
        );
        assert_eq!(text("SELECT prompt FROM automation_action_step WHERE id = 11"), "take one");
        assert_eq!(
            one("SELECT entry_step_id FROM automation_action WHERE id = 7"),
            11,
            "the step an action starts at is the row it was",
        );
        assert_eq!(
            text("SELECT dataset FROM change_feed WHERE id = 91"),
            "automation_action_step",
            "and what the ledger hands a carrier is a key `sync records` answers to",
        );
        // The `REFERENCES` clauses were rewritten with the table, and a write is the proof of it:
        // left naming a table that is gone, this insert would fail rather than land.
        conn.execute(
            "INSERT INTO automation_action_step \
                 (id, action_id, name, prompt, order_key, created_at, updated_at) \
             VALUES (12, 7, '点検', 'look at it', 'a1', '2026-01-02T03:04:05Z', \
                 '2026-01-02T03:04:05Z')",
            [],
        )
        .expect("a step still hangs on its action");
        conn.execute("UPDATE automation_action SET entry_step_id = 12 WHERE id = 7", [])
            .expect("and an action still names one of them");
        std::fs::remove_dir_all(&dir).ok();

        let dir = scratch("step-after-its-action-baseline");
        let engine = store_at(&dir, OLDEST_FROZEN_VERSION);
        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();
        let conn = engine.conn();
        let one = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(
            one("SELECT COUNT(*) FROM sqlite_master \
                 WHERE type = 'table' AND name = 'automation_step'"),
            0,
            "the table v50 lays down on a store that never had one goes",
        );
        assert_eq!(
            one("SELECT COUNT(*) FROM pragma_table_info('automation_action_step') \
                 WHERE name = 'automation_id'"),
            0,
            "and it is not carried over the table genesis built",
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **v56 drops the note table no registry has** (`AMB-D-949`).
    ///
    /// The store that carries it this far is the one the fold passed over: born below v50, handed
    /// today's registry by genesis, and then handed v50's frozen text on top of that. The chain is
    /// run to v55 first so the table is seen standing, and stopped at v56 rather than run whole —
    /// what the assertions after it name is this step's work and no other's.
    #[test]
    fn the_note_table_v50_lays_down_is_dropped() {
        let dir = scratch("step-note-baseline");
        let engine = store_at(&dir, OLDEST_FROZEN_VERSION);
        let standing = |table: &str| -> i64 {
            engine
                .conn()
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    [table],
                    |r| r.get(0),
                )
                .unwrap()
        };

        run(&engine, &dir, steps_through(55), &mut crate::progress::ignore).unwrap();
        assert_eq!(
            standing("automation_step_note"),
            1,
            "v50 lays the table down on a store that never asked for it",
        );

        run(&engine, &dir, steps_through(56), &mut crate::progress::ignore).unwrap();

        assert_eq!(standing("automation_step_note"), 0, "and the step after v55 takes it away");
        std::fs::remove_dir_all(&dir).ok();

        // That this step reaches **only** the name no registry ever had is drawn on a store that
        // carries the declared one: a store born at v53 gets `automation_placement_note` from that
        // version's frozen text, and stands there at v56 — v59 is what takes it
        // (the_shared_documents_go_and_an_action_says_what_it_is_for).
        let dir = scratch("step-note-v53");
        let engine = store_at(&dir, 53);
        run(&engine, &dir, steps_through(56), &mut crate::progress::ignore).unwrap();
        assert_eq!(
            engine
                .conn()
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master \
                     WHERE type = 'table' AND name = 'automation_placement_note'",
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap(),
            1,
            "the note table the registry did declare is left where it stands",
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **v55 joins what an action declares to the step inside it** (`AMB-T-5311`).
    ///
    /// The store is written in v53's shape — an action of one step, declaring the same names twice over
    /// — and comes out with a line drawn for every name the two share, and none for a name only one of
    /// them carries. An action of two steps is left alone: which of them leaves by which way out is
    /// nobody's to guess.
    #[test]
    fn the_chain_joins_the_action_to_the_step_inside_it() {
        const STAMP: &str = "'2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z'";
        let dir = scratch("join-the-action-v53");
        let engine = store_at(&dir, 53);
        engine
            .conn()
            .execute_batch(&format!(
                "INSERT INTO project (id, name, notes, order_key, created_at, updated_at) \
                   VALUES (1, 'amenbo', '', 'a0', {STAMP});
                 INSERT INTO automation_action (id, project_id, name, entry_step_id, order_key, created_at, updated_at) \
                   VALUES (7, 1, '点検する', NULL, 'a0', {STAMP});
                 INSERT INTO automation_step (id, action_id, name, prompt, agent, model, interactive, work_dir_ref, report_to_task, show_history, order_key, created_at, updated_at) \
                   VALUES (11, 7, '点検する', 'look', 'claude', NULL, 0, NULL, 0, 1, 'a0', {STAMP});
                 INSERT INTO automation_action (id, project_id, name, entry_step_id, order_key, created_at, updated_at) \
                   VALUES (8, 1, '二手で直す', NULL, 'a1', {STAMP});
                 INSERT INTO automation_step (id, action_id, name, prompt, agent, model, interactive, work_dir_ref, report_to_task, show_history, order_key, created_at, updated_at) \
                   VALUES (12, 8, '直す', 'fix', 'claude', NULL, 0, NULL, 0, 1, 'a0', {STAMP});
                 INSERT INTO automation_step (id, action_id, name, prompt, agent, model, interactive, work_dir_ref, report_to_task, show_history, order_key, created_at, updated_at) \
                   VALUES (13, 8, '確かめる', 'check', 'claude', NULL, 0, NULL, 0, 1, 'a1', {STAMP});
                 UPDATE automation_action SET entry_step_id = 11 WHERE id = 7;
                 UPDATE automation_action SET entry_step_id = 12 WHERE id = 8;
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name, order_key, created_at, updated_at) VALUES \
                   (21, 'step', 11, NULL, 'a0', {STAMP}), \
                   (22, 'step', 11, '*', 'a1', {STAMP}), \
                   (23, 'step', 11, '直すところがある', 'a2', {STAMP}), \
                   (24, 'step', 11, '中だけの終わり', 'a3', {STAMP}), \
                   (25, 'action', 7, NULL, 'a0', {STAMP}), \
                   (26, 'action', 7, '*', 'a1', {STAMP}), \
                   (27, 'action', 7, '直すところがある', 'a2', {STAMP}), \
                   (28, 'step', 12, NULL, 'a0', {STAMP}), \
                   (29, 'action', 8, NULL, 'a0', {STAMP});
                 INSERT INTO automation_port (id, owner_kind, owner_id, direction, name, kind, required, order_key, created_at, updated_at) VALUES \
                   (31, 'action', 7, 'in', '差分', 'file', 1, 'a0', {STAMP}), \
                   (32, 'step', 11, 'in', '差分', 'file', 1, 'a0', {STAMP}), \
                   (33, 'action', 7, 'in', '誰も読まない', 'value', 0, 'a1', {STAMP});",
            ))
            .unwrap();

        // Through v61: v62 keys what this step names (`key_the_ways_out`), and is read on its own.
        run(&engine, &dir, steps_through(61), &mut crate::progress::ignore).unwrap();

        let conn = engine.conn();
        let one = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        let names = {
            let mut stmt = conn
                .prepare(
                    "SELECT exit_name, exit_to FROM automation_edge \
                     WHERE owner_kind = 'action' AND owner_id = 7 AND ends = 'exit' \
                     ORDER BY order_key",
                )
                .unwrap();
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?)))
                .unwrap();
            rows.filter_map(|r| r.ok()).collect::<Vec<_>>()
        };
        assert_eq!(
            names,
            vec![
                (None, None),
                (Some("*".to_string()), Some("*".to_string())),
                (Some("直すところがある".to_string()), Some("直すところがある".to_string())),
            ],
            "every way out the two share is joined, and the one only the step has is not",
        );
        assert_eq!(
            one("SELECT COUNT(*) FROM automation_edge WHERE owner_kind = 'action' AND owner_id = 8"),
            0,
            "an action of two steps is left to its author",
        );
        assert_eq!(
            one("SELECT COUNT(*) FROM automation_wire WHERE owner_kind = 'action' AND owner_id = 7 \
                   AND from_id = 0 AND from_port_name = '差分' AND to_id = 11 AND to_port_name = '差分'"),
            1,
            "the input both declare is wired from the action onto the step",
        );
        assert_eq!(
            one("SELECT COUNT(*) FROM automation_wire WHERE from_port_name = '誰も読まない'"),
            0,
            "and the one the step does not take in reaches nothing",
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **v58 wires what the lone step hands on out to the action** (`AMB-T-5341`).
    ///
    /// The store is written in v53's shape, with an output on two of the step's ways out: one the
    /// action carries a way out and an output of the same name for, and one it does not. Only the
    /// first is wired out. A wire the author had already drawn between those same two ends is not
    /// drawn twice, and an action of two steps is left alone.
    #[test]
    fn the_chain_wires_what_a_lone_step_hands_on_out_to_its_action() {
        const STAMP: &str = "'2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z'";
        let dir = scratch("wire-the-outputs-v53");
        let engine = store_at(&dir, 53);
        engine
            .conn()
            .execute_batch(&format!(
                "INSERT INTO project (id, name, notes, order_key, created_at, updated_at) \
                   VALUES (1, 'amenbo', '', 'a0', {STAMP});
                 INSERT INTO automation_action (id, project_id, name, entry_step_id, order_key, created_at, updated_at) \
                   VALUES (7, 1, '点検する', NULL, 'a0', {STAMP});
                 INSERT INTO automation_step (id, action_id, name, prompt, agent, model, interactive, work_dir_ref, report_to_task, show_history, order_key, created_at, updated_at) \
                   VALUES (11, 7, '点検する', 'look', 'claude', NULL, 0, NULL, 0, 1, 'a0', {STAMP});
                 INSERT INTO automation_action (id, project_id, name, entry_step_id, order_key, created_at, updated_at) \
                   VALUES (8, 1, '二手で直す', NULL, 'a1', {STAMP});
                 INSERT INTO automation_step (id, action_id, name, prompt, agent, model, interactive, work_dir_ref, report_to_task, show_history, order_key, created_at, updated_at) VALUES \
                   (12, 8, '直す', 'fix', 'claude', NULL, 0, NULL, 0, 1, 'a0', {STAMP}), \
                   (13, 8, '確かめる', 'check', 'claude', NULL, 0, NULL, 0, 1, 'a1', {STAMP});
                 UPDATE automation_action SET entry_step_id = 11 WHERE id = 7;
                 UPDATE automation_action SET entry_step_id = 12 WHERE id = 8;
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name, order_key, created_at, updated_at) VALUES \
                   (21, 'step', 11, NULL, 'a0', {STAMP}), \
                   (23, 'step', 11, '直すところがある', 'a2', {STAMP}), \
                   (24, 'step', 11, '中だけの終わり', 'a3', {STAMP}), \
                   (25, 'action', 7, NULL, 'a0', {STAMP}), \
                   (27, 'action', 7, '直すところがある', 'a2', {STAMP}), \
                   (28, 'step', 12, NULL, 'a0', {STAMP}), \
                   (29, 'action', 8, NULL, 'a0', {STAMP});
                 INSERT INTO automation_port (id, owner_kind, owner_id, direction, name, kind, required, order_key, created_at, updated_at) VALUES \
                   (41, 'exit', 21, 'out', '報告', 'file', 1, 'a0', {STAMP}), \
                   (42, 'exit', 25, 'out', '報告', 'file', 1, 'a0', {STAMP}), \
                   (43, 'exit', 23, 'out', '直すところ', 'value', 1, 'a0', {STAMP}), \
                   (44, 'exit', 27, 'out', '直すところ', 'value', 1, 'a0', {STAMP}), \
                   (45, 'exit', 24, 'out', '中だけの値', 'value', 0, 'a0', {STAMP}), \
                   (46, 'exit', 28, 'out', '報告', 'file', 1, 'a0', {STAMP}), \
                   (47, 'exit', 29, 'out', '報告', 'file', 1, 'a0', {STAMP});
                 INSERT INTO automation_wire (id, owner_kind, owner_id, from_id, from_exit_name, from_port_name, to_id, to_port_name, created_at, updated_at) \
                   VALUES (51, 'action', 7, 11, NULL, '報告', 0, '報告', {STAMP});",
            ))
            .unwrap();

        // Through v61: v62 keys what this step names (`key_the_ways_out`), and is read on its own.
        run(&engine, &dir, steps_through(61), &mut crate::progress::ignore).unwrap();

        let conn = engine.conn();
        let drawn = {
            let mut stmt = conn
                .prepare(
                    "SELECT from_exit_name, from_port_name FROM automation_wire \
                     WHERE owner_kind = 'action' AND owner_id = 7 AND to_id = 0 ORDER BY id",
                )
                .unwrap();
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?)))
                .unwrap();
            rows.filter_map(|r| r.ok()).collect::<Vec<_>>()
        };
        assert_eq!(
            drawn,
            vec![
                (None, "報告".to_string()),
                (Some("直すところがある".to_string()), "直すところ".to_string()),
            ],
            "the output both carry is wired out once, and the wire already there is not doubled; \
             the output only the step carries reaches nothing",
        );
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM automation_wire WHERE owner_kind = 'action' AND owner_id = 8",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap(),
            0,
            "an action of two steps is left to its author",
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **v59 takes the shared documents away and gives an action a note** (`AMB-D-952`).
    ///
    /// The store reached v53 with a document on it and a link handing it to a placement, and with
    /// the document's body copied into the word index. It comes out with neither table, with
    /// nothing left of the document in `search_doc`, and with the column the build screen draws
    /// what an action is for from. The third name of that family went at v56
    /// (the_note_table_v50_lays_down_is_dropped).
    #[test]
    fn the_shared_documents_go_and_an_action_says_what_it_is_for() {
        let dir = scratch("shared-documents-v53");
        let engine = store_at(&dir, 53);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name, notes, order_key, created_at, updated_at) \
                   VALUES (1, 'amenbo', '', 'a0', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');
                 INSERT INTO automation_action (id, project_id, name, order_key, created_at, updated_at) \
                   VALUES (7, 1, '点検する', 'a0', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');
                 INSERT INTO automation (id, project_id, name, notes, preamble, archived, order_key, created_at, updated_at) \
                   VALUES (3, 1, '1件やりきる', '', '', 0, 'a0', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');
                 INSERT INTO automation_placement (id, automation_id, action_id, order_key, created_at, updated_at) \
                   VALUES (11, 3, 7, 'a0', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');
                 INSERT INTO automation_note (id, automation_id, name, body, order_key, created_at, updated_at) \
                   VALUES (61, 3, '運転規約', '…', 'a0', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');
                 INSERT INTO automation_placement_note (id, placement_id, note_id, order_key, created_at, updated_at) \
                   VALUES (71, 11, 61, 'a0', '2026-01-02T03:04:05Z', '2026-01-02T03:04:05Z');
                 INSERT INTO search_doc (owner_kind, owner_id, field, norm) \
                   VALUES ('automation_note', 61, 'body', '…');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        let conn = engine.conn();
        let one = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        for gone in ["automation_note", "automation_placement_note"] {
            assert_eq!(
                one(&format!(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = '{gone}'"
                )),
                0,
                "`{gone}` is gone",
            );
        }
        assert_eq!(
            one("SELECT COUNT(*) FROM search_doc WHERE owner_kind = 'automation_note'"),
            0,
            "and the copies the index took of their bodies went with them",
        );
        assert_eq!(
            one("SELECT COUNT(*) FROM pragma_table_info('automation_action') WHERE name = 'note'"),
            1,
            "an action says what it is for",
        );
        conn.execute("UPDATE automation_action SET note = 'ここを読んでから' WHERE id = 7", [])
            .expect("and the column takes a write");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_chain_gives_a_bound_folder_an_id_and_keeps_the_pair_unique() {
        // The last version whose bindings were keyed by the pair alone, named literally: the question is
        // about that step, and a store born at v25 is handed the id by genesis with nothing to migrate.
        const KEYLESS_BINDING_VERSION: i64 = 24;
        for born in OLDEST_FROZEN_VERSION..=KEYLESS_BINDING_VERSION {
            let dir = scratch(&format!("binding-id-v{born}"));
            let engine = store_at(&dir, born);
            // Written out of order on purpose: what numbers them is the set's order, not this one.
            engine
                .conn()
                .execute_batch(
                    "INSERT INTO binding_project_dir (project_id, dir) \
                       VALUES (2, '/work/c'), (1, '/work/b'), (1, '/work/a');",
                )
                .unwrap();

            run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

            let rows = |sql: &str| -> Vec<(i64, i64, String)> {
                let conn = engine.conn();
                let mut stmt = conn.prepare(sql).unwrap();
                let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
                rows.filter_map(|r| r.ok()).collect()
            };
            assert_eq!(
                rows("SELECT id, project_id, dir FROM binding_project_dir ORDER BY id"),
                vec![
                    (1, 1, "/work/a".to_string()),
                    (2, 1, "/work/b".to_string()),
                    (3, 2, "/work/c".to_string()),
                ],
                "v{born}: every folder keeps its project and its path, and is numbered in the set's order",
            );
            assert!(
                engine
                    .conn()
                    .execute(
                        "INSERT INTO binding_project_dir (project_id, dir) VALUES (1, '/work/a')",
                        [],
                    )
                    .is_err(),
                "v{born}: one folder is still recorded for one project once",
            );
            engine.conn().execute("DELETE FROM binding_project_dir WHERE id = 3", []).unwrap();
            engine
                .conn()
                .execute("INSERT INTO binding_project_dir (project_id, dir) VALUES (2, '/work/d')", [])
                .unwrap();
            assert_eq!(
                rows("SELECT id, project_id, dir FROM binding_project_dir WHERE dir = '/work/d'"),
                vec![(4, 2, "/work/d".to_string())],
                "v{born}: the number an unbound folder held is retired, not handed on",
            );
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    /// v44 in full, on the shape v43 left behind: an outbox under the mechanism's spelling, with an event
    /// in it and all three of its `store_meta` keys written beside it. The rename must be a rename —
    /// the row, the id it was numbered with and the high-water mark the next id comes from all stay what
    /// they were, and each key's value arrives under the new spelling with nothing left at the old one. A
    /// cursor left behind would read back as a drive that had walked nothing, and every event still in
    /// the table would be carried out a second time.
    #[test]
    fn the_outbox_and_its_cursors_lose_the_mechanisms_spelling() {
        let dir = scratch("outbox-rename");
        let engine = store_at(&dir, 43);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO plugin_outbox (id, event, record_id, actor, at, project)
                     VALUES (17, 'task.done', 9, 'ai', '2026-09-15T09:00:00Z', 3);
                 INSERT INTO store_meta (key, value) VALUES
                     ('plugin_dispatch_cursor', '17'),
                     ('plugin_dispatch_cursor_face', 'cli'),
                     ('plugin_outbox_truncated_through', '4');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        assert!(
            !table_is_here(&engine.conn().unchecked_transaction().unwrap(), "plugin_outbox").unwrap(),
            "nothing is left under the old name for a later reader to find",
        );
        let row: (i64, String, i64, Option<i64>) = engine
            .conn()
            .query_row("SELECT id, event, record_id, project FROM outbox", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .expect("the event that was in the outbox is in the outbox");
        assert_eq!(row, (17, "task.done".to_string(), 9, Some(3)));
        for (key, value) in [
            (crate::outbox_drive::CURSOR_META, "17"),
            (crate::outbox_drive::CURSOR_FACE_META, "cli"),
            ("outbox_truncated_through", "4"),
        ] {
            assert_eq!(engine.get_meta(key).unwrap().as_deref(), Some(value), "{key} carries what it held");
        }
        for gone in
            ["plugin_dispatch_cursor", "plugin_dispatch_cursor_face", "plugin_outbox_truncated_through"]
        {
            assert_eq!(engine.get_meta(gone).unwrap(), None, "{gone} is not left standing beside its heir");
        }
        engine
            .conn()
            .execute(
                "INSERT INTO outbox (event, record_id, actor, at) \
                 VALUES ('task.created', 10, 'ai', '2026-09-15T09:00:01Z')",
                [],
            )
            .unwrap();
        let next: i64 = engine
            .conn()
            .query_row("SELECT MAX(id) FROM outbox", [], |r| r.get(0))
            .unwrap();
        assert_eq!(next, 18, "the id the table had reached is still the one the next event comes after");
        std::fs::remove_dir_all(&dir).ok();
    }
    /// v45 in full: the panes kept in the arrangement come out with drawn ids, and the home each of
    /// the two place-resumed providers was running in comes out under the same new name. A home left
    /// behind would be the pane's conversation, standing under a number nothing claims any more —
    /// and the pane itself opening an empty one beside it.
    #[test]
    fn the_panes_are_drawn_afresh_and_their_homes_move_with_them() {
        let dir = scratch("pane-ids");
        let engine = store_at(&dir, 44);
        engine
            .set_meta(
                "talk.layout",
                Some(
                    r#"{"project":1,"panes":[
                        {"id":"1","project":1,"agent":"codex-cli","resume":"/data/codex-homes/1"},
                        {"id":"2","project":1,"agent":"gemini-cli","resume":"/data/gemini-homes/2"},
                        {"id":"3","project":1,"agent":"claude-code","resume":"0f9c-3"}]}"#,
                ),
            )
            .unwrap();
        std::fs::create_dir_all(dir.join("codex-homes/1")).unwrap();
        std::fs::write(dir.join("codex-homes/1/auth.json"), "{}").unwrap();
        std::fs::create_dir_all(dir.join("gemini-homes/2/.gemini")).unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        let kept = engine.get_meta("talk.layout").unwrap().expect("the arrangement");
        let row: serde_json::Value = serde_json::from_str(&kept).unwrap();
        let ids: Vec<String> = row["panes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|pane| pane["id"].as_str().unwrap().to_string())
            .collect();
        for id in &ids {
            assert_eq!(id.len(), 36, "a pane's id is a UUID now, not a count: {id}");
            assert_eq!(id.matches('-').count(), 4, "{id}");
        }
        assert_ne!(ids[0], ids[1], "and each pane is drawn its own");

        assert!(
            dir.join("codex-homes").join(&ids[0]).join("auth.json").is_file(),
            "the home the first pane was running in is under its new name, with what was in it",
        );
        assert!(!dir.join("codex-homes/1").exists(), "and nothing is left under the old one");
        assert!(dir.join("gemini-homes").join(&ids[1]).join(".gemini").is_dir());
        assert!(!dir.join("gemini-homes/2").exists());

        // The way back for those two *is* the path of that directory, so it moves with the name.
        let resume = |at: usize| row["panes"][at]["resume"].as_str().unwrap().to_string();
        assert_eq!(resume(0), format!("/data/codex-homes/{}", ids[0]));
        assert_eq!(resume(1), format!("/data/gemini-homes/{}", ids[1]));
        // And a handle that is a session id rather than a place is left as it was, however it ends.
        assert_eq!(resume(2), "0f9c-3", "a session id carries nothing of the pane's id");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v46: the two tables the session a task or a decision was made in is kept in, on a store that
    /// predates them. Genesis usually gets there first, so what this asks is that the chain lands on
    /// the same shape either way — the unique index included, which is what says one owner has at most
    /// one answer.
    #[test]
    fn the_chain_gives_a_store_the_tables_a_pane_is_recorded_in() {
        let dir = scratch("made-in");
        let engine = store_at(&dir, 45);

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let tx = engine.conn().unchecked_transaction().unwrap();
        for (table, owner, index) in [
            ("task_made_in", "task_id", "task_made_in_by_task"),
            ("decision_made_in", "decision_id", "decision_made_in_by_decision"),
        ] {
            assert!(table_is_here(&tx, table).unwrap(), "{table}");
            let cols = column_names(&tx, table).unwrap();
            for name in [owner, "pane", "pane_name", "pane_resume"] {
                assert!(cols.iter().any(|c| c == name), "{table}.{name}");
            }
            let unique: bool = tx
                .prepare("SELECT \"unique\" FROM pragma_index_list(?1) WHERE name = ?2")
                .unwrap()
                .query_row(rusqlite::params![table, index], |r| r.get(0))
                .unwrap();
            assert!(unique, "{index} is what says one owner has at most one answer");
            let rows: i64 = tx
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(rows, 0, "{table}: there is nothing to seed it from");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A machine that never opened the talk window has no row to convert, and one whose row will not
    /// parse has nothing readable in it — neither is a reason to refuse the rest of the chain.
    #[test]
    fn a_store_with_no_arrangement_to_draw_passes_the_step() {
        let dir = scratch("pane-ids-none");
        let engine = store_at(&dir, 44);
        engine.set_meta("talk.layout", Some("{not json")).unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        assert_eq!(engine.get_meta("talk.layout").unwrap().as_deref(), Some("{not json"));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v48 in full: the closed set narrows to the two values that outlive the acceptance, and every
    /// row lands on one of them (`AMB-D-918`). `accepted` is `decided` under a new name; `proposed`
    /// goes to `rejected`, because `draft` was seeded `0` by v47 and neither of the other two homes
    /// tells the truth about a proposal nobody ruled on. The empty status a row caught mid-create
    /// carries is left where it is — it is not one of the three the step speaks for.
    #[test]
    fn the_proposal_is_folded_away_and_the_acceptance_is_renamed() {
        let dir = scratch("decision-status-fold");
        let engine = store_at(&dir, 47);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO decision (id, project_id, title, body, status, created_at, updated_at) VALUES
                     (1, 1, 'settled',  '', 'accepted', '2025-12-01T00:00:00Z', '2025-12-01T00:00:00Z'),
                     (2, 1, 'proposed', '', 'proposed', '2025-11-01T00:00:00Z', '2025-11-01T00:00:00Z'),
                     (3, 1, 'declined', '', 'rejected', '2025-10-01T00:00:00Z', '2025-10-01T00:00:00Z'),
                     (4, 1, '',         '', '',         '',                     '');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let folded: Vec<(i64, String)> = {
            let conn = engine.conn();
            let mut stmt = conn.prepare("SELECT id, status FROM decision ORDER BY id").unwrap();
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            rows.filter_map(|r| r.ok()).collect()
        };
        assert_eq!(
            folded,
            vec![
                (1, "decided".to_string()),
                (2, "rejected".to_string()),
                (3, "rejected".to_string()),
                (4, String::new()),
            ],
        );

        let declared = declared_sql(&engine, "decision");
        assert!(
            declared.contains("CHECK(status IN ('', 'decided', 'rejected'))"),
            "the closed set is the new one: {declared}"
        );
        assert!(
            engine
                .conn()
                .execute(
                    "UPDATE decision SET status = 'accepted' WHERE id = 1",
                    [],
                )
                .is_err(),
            "and the retired value is refused on the way in, not merely absent"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v62 in full: every line and every record keys the way out it named (`AMB-D-961`). A line whose
    /// name no way out carries any more goes; a copy whose step is gone keeps its ways out under ids
    /// below zero; and a record with no name reads as the unnamed way out where the step had finished,
    /// and as none where it was still running.
    #[test]
    fn the_chain_keys_every_way_out_a_line_or_a_record_named() {
        let dir = scratch("key-the-ways-out");
        let engine = store_at(&dir, 61);
        engine
            .conn()
            .execute_batch(
                r#"INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'A');
                 INSERT INTO automation_action (id, project_id, name) VALUES (7, 1, '点検する');
                 INSERT INTO automation_action_step (id, action_id, name, agent) VALUES (11, 7, '点検する', 'claude');
                 INSERT INTO automation_placement (id, automation_id, action_id) VALUES (3, 1, 7);
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name) VALUES
                     (21, 'step', 11, NULL), (22, 'step', 11, '*'), (23, 'step', 11, '直す'),
                     (25, 'action', 7, NULL), (26, 'action', 7, '*'), (27, 'action', 7, '直す');
                 INSERT INTO automation_port (id, owner_kind, owner_id, direction, name, kind) VALUES
                     (41, 'exit', 23, 'out', 'メモ', 'value'), (42, 'exit', 27, 'out', 'メモ', 'value'),
                     (43, 'action', 7, 'in', '差分', 'value'), (44, 'step', 11, 'in', '差分', 'value'),
                     (45, 'action', 7, 'in', 'メモ', 'value');
                 INSERT INTO automation_edge (id, owner_kind, owner_id, from_id, exit_name, ends, exit_to) VALUES
                     (61, 'automation', 1, 3, '直す', 'done', NULL),
                     (62, 'automation', 1, 3, NULL, 'done', NULL),
                     (63, 'action', 7, 11, '直す', 'exit', '直す'),
                     (64, 'action', 7, 11, NULL, 'exit', NULL),
                     (65, 'action', 7, 11, '改名前', 'done', NULL),
                     (66, 'action', 7, 11, '*', 'exit', '消えた');
                 INSERT INTO automation_wire (id, owner_kind, owner_id, from_id, from_exit_name, from_port_name, to_id, to_port_name) VALUES
                     (71, 'action', 7, 11, '直す', 'メモ', 0, 'メモ'),
                     (72, 'action', 7, 0, NULL, '差分', 11, '差分'),
                     (73, 'automation', 1, 3, '直す', 'メモ', 3, 'メモ'),
                     (74, 'action', 7, 11, '改名前', 'メモ', 0, 'メモ');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'running');
                 INSERT INTO automation_run_def (id, run_id, placement_id, step_id, name, agent, exits, ins, cfg) VALUES
                     (81, 1, 3, 11, '点検する', 'claude',
                      '[{"name":null,"outs":[]},{"name":"*","outs":[]},{"name":"直す","outs":[]}]', '[]', '{}'),
                     (82, 1, NULL, NULL, '消えた', 'claude',
                      '[{"name":null,"outs":[]},{"name":"戻す","outs":[]}]', '[]', '{}');
                 INSERT INTO automation_run_step (id, run_id, run_def_id, seq, exit_name, status) VALUES
                     (91, 1, 81, 1, '直す', 'done'),
                     (92, 1, 81, 2, NULL, 'done'),
                     (93, 1, 82, 3, '戻す', 'done'),
                     (94, 1, 81, 4, NULL, 'running');
                 INSERT INTO automation_run_value (id, run_step_id, direction, exit_name, name, kind) VALUES
                     (101, 91, 'out', '直す', 'メモ', 'value'),
                     (102, 92, 'out', NULL, 'メモ', 'value'),
                     (103, 94, 'out', NULL, 'メモ', 'value'),
                     (104, 91, 'in', NULL, '差分', 'value');"#,
            )
            .unwrap();

        run(&engine, &dir, steps_through(165), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 165);
        let conn = engine.conn();
        let rows = |sql: &str| -> Vec<(i64, Option<i64>, Option<i64>)> {
            let mut stmt = conn.prepare(sql).unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };
        assert_eq!(
            rows("SELECT id, exit_id, exit_to_id FROM automation_edge ORDER BY id"),
            vec![
                (61, Some(27), None),
                (62, Some(25), None),
                (63, Some(23), Some(27)),
                (64, Some(21), Some(25)),
                (66, Some(22), None),
            ],
            "the edge on a name nobody carries went; the one returning to one keeps no key",
        );
        assert_eq!(
            rows("SELECT id, from_exit_id, to_id FROM automation_wire ORDER BY id"),
            vec![(71, Some(23), Some(0)), (72, None, Some(11)), (73, Some(27), Some(3))],
        );
        let copies: Vec<(i64, String)> = {
            let mut stmt = conn.prepare("SELECT id, exits FROM automation_run_def ORDER BY id").unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect()
        };
        let ids = |json: &str| -> Vec<i64> {
            serde_json::from_str::<Vec<crate::model::RunDefExit>>(json)
                .expect("a copy reads back as today's shape")
                .iter()
                .map(|e| e.id)
                .collect()
        };
        assert_eq!(ids(&copies[0].1), vec![21, 22, 23], "from the live rows");
        assert_eq!(ids(&copies[1].1), vec![-1, -2], "the step is gone, so below zero");
        assert_eq!(
            rows("SELECT id, exit_id, NULL FROM automation_run_step ORDER BY id"),
            vec![(91, Some(23), None), (92, Some(21), None), (93, Some(-2), None), (94, None, None)],
            "a finished step with no name left by the unnamed way out; a running one by none",
        );
        assert_eq!(
            rows("SELECT id, exit_id, NULL FROM automation_run_value ORDER BY id"),
            vec![(101, Some(23), None), (102, Some(21), None), (103, None, None), (104, None, None)],
        );
        for (table, column) in [
            ("automation_edge", "exit_name"),
            ("automation_edge", "exit_to"),
            ("automation_wire", "from_exit_name"),
            ("automation_run_step", "exit_name"),
            ("automation_run_value", "exit_name"),
        ] {
            let held: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name = ?2",
                    [table, column],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(held, 0, "{table}.{column} is gone");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v66 in full: a copy in a run that can still open a step carries what follows each of its ways
    /// out — the line inside the action as it stands, and, where that returns to one of the action's
    /// ways out, the automation's line from that way out going on to the step the next placement opens
    /// first — and the copy the run starts at is marked. A copy in an ended run is left.
    #[test]
    fn the_chain_copies_the_lines_into_a_run_that_can_still_open_a_step() {
        let dir = scratch("copy-the-lines");
        let engine = store_at(&dir, 65);
        engine
            .conn()
            .execute_batch(
                r#"INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'A');
                 INSERT INTO automation_action (id, project_id, name) VALUES (7, 1, '書いて見直す'), (8, 1, '出す');
                 INSERT INTO automation_action_step (id, action_id, name) VALUES
                     (11, 7, '書く'), (12, 7, '見直す'), (13, 8, '出す');
                 UPDATE automation_action SET entry_step_id = 11 WHERE id = 7;
                 UPDATE automation_action SET entry_step_id = 13 WHERE id = 8;
                 INSERT INTO automation_placement (id, automation_id, action_id) VALUES (3, 1, 7), (4, 1, 8);
                 UPDATE automation SET entry_placement_id = 3 WHERE id = 1;
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name) VALUES
                     (21, 'step', 11, NULL), (22, 'step', 12, NULL), (25, 'action', 7, NULL);
                 INSERT INTO automation_edge (id, owner_kind, owner_id, from_id, exit_id, to_id, ends, exit_to_id, max_times) VALUES
                     (61, 'action', 7, 11, 21, 12, 'go', NULL, 3),
                     (62, 'action', 7, 12, 22, NULL, 'exit', 25, NULL),
                     (63, 'automation', 1, 3, 25, 4, 'go', NULL, NULL);
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES
                     (1, 1, 1, 'running'), (2, 1, 1, 'completed');
                 INSERT INTO automation_run_def (id, run_id, placement_id, step_id, name, agent, exits, ins, cfg) VALUES
                     (81, 1, 3, 11, '書く', 'claude', '[{"id":21,"name":null,"outs":[]}]', '[]', '[]'),
                     (82, 1, 3, 12, '見直す', 'claude', '[{"id":22,"name":null,"outs":[]}]', '[]', '[]'),
                     (83, 1, 4, 13, '出す', 'claude', '[]', '[]', '[]'),
                     (84, 2, 3, 11, '書く', 'claude', '[{"id":21,"name":null,"outs":[]}]', '[]', '[]');"#,
            )
            .unwrap();

        // Stop at v131: v132 takes the automation's entry and the copy's mark away.
        run(&engine, &dir, steps_through(131), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 131);
        let conn = engine.conn();
        let exits = |id: i64| -> Vec<crate::model::RunDefExit> {
            let json: String = conn
                .query_row("SELECT exits FROM automation_run_def WHERE id = ?1", [id], |r| r.get(0))
                .unwrap();
            serde_json::from_str(&json).expect("a copy reads back as today's shape")
        };
        use crate::model::{AutomationEnds, AutomationPictureOwner, RunDefLine};
        let inside = exits(81);
        assert_eq!(
            inside[0].then,
            Some(RunDefLine {
                edge_id: 61,
                picture: AutomationPictureOwner::Action,
                from_id: 11,
                exit_id: 21,
                ends: AutomationEnds::Go,
                placement_id: Some(3),
                step_id: Some(12),
                max_times: Some(3),
            }),
            "inside the action, on to its next step",
        );
        assert_eq!(inside[0].returns_to, None);
        let across = exits(82);
        assert_eq!(
            across[0].then,
            Some(RunDefLine {
                edge_id: 63,
                picture: AutomationPictureOwner::Automation,
                from_id: 3,
                exit_id: 25,
                ends: AutomationEnds::Go,
                placement_id: Some(4),
                step_id: Some(13),
                max_times: None,
            }),
            "out across the automation, to the step the next placement opens first",
        );
        assert_eq!(across[0].returns_to, Some(25));
        assert_eq!(exits(84)[0].then, None, "an ended run is not given today's lines");
        let marked: Vec<i64> = {
            let mut stmt = conn.prepare("SELECT id FROM automation_run_def WHERE entry = 1 ORDER BY id").unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        assert_eq!(marked, vec![81], "the copy the running run starts at, and no other");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v65 in full: every wire keys its two ports, a run's copies hold each port's id beside its name —
    /// below zero where the port is gone — an input's sources key the output they come from, and a
    /// value keys the port it went through, taking the way out that port hangs on where it had none yet
    /// (`AMB-D-961`). A wire on a name no port carries any more goes.
    #[test]
    fn the_chain_keys_every_port_a_wire_a_copy_or_a_value_named() {
        let dir = scratch("key-the-ports");
        let engine = store_at(&dir, 64);
        engine
            .conn()
            .execute_batch(
                r#"INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'A');
                 INSERT INTO automation_action (id, project_id, name) VALUES (7, 1, '書く'), (8, 1, '読む');
                 INSERT INTO automation_action_step (id, action_id, name) VALUES (11, 7, '書く'), (12, 8, '読む');
                 INSERT INTO automation_placement (id, automation_id, action_id) VALUES (3, 1, 7), (4, 1, 8);
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name) VALUES
                     (21, 'step', 11, NULL), (25, 'action', 7, NULL);
                 INSERT INTO automation_edge (id, owner_kind, owner_id, from_id, exit_id, ends, exit_to_id) VALUES
                     (61, 'action', 7, 11, 21, 'exit', 25);
                 INSERT INTO automation_port (id, owner_kind, owner_id, direction, name, kind) VALUES
                     (31, 'exit', 21, 'out', 'メモ', 'value'), (32, 'exit', 25, 'out', 'メモ', 'value'),
                     (33, 'action', 8, 'in', 'メモ', 'value'), (34, 'step', 12, 'in', 'メモ', 'value');
                 INSERT INTO automation_wire (id, owner_kind, owner_id, from_id, from_exit_id, from_port_name, to_id, to_port_name) VALUES
                     (71, 'action', 7, 11, 21, 'メモ', 0, 'メモ'),
                     (72, 'automation', 1, 3, 25, 'メモ', 4, 'メモ'),
                     (73, 'action', 8, 0, NULL, 'メモ', 12, 'メモ'),
                     (74, 'action', 8, 0, NULL, '消えた', 12, 'メモ');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'running');
                 INSERT INTO automation_run_def (id, run_id, placement_id, step_id, name, agent, exits, ins, cfg) VALUES
                     (81, 1, 3, 11, '書く', 'claude',
                      '[{"id":21,"name":null,"outs":[{"name":"メモ","kind":"value","required":true}]}]', '[]', '[]'),
                     (82, 1, 4, 12, '読む', 'claude', '[]',
                      '[{"name":"メモ","kind":"value","required":false,"from":[{"placement_id":3,"step_id":11,"exit_id":21,"port":"メモ"}]}]', '[]'),
                     (83, 1, NULL, NULL, '消えた', 'claude',
                      '[{"id":-1,"name":null,"outs":[{"name":"古い","kind":"value","required":false}]}]', '[]', '[]');
                 INSERT INTO automation_run_step (id, run_id, run_def_id, seq, exit_id, status) VALUES
                     (91, 1, 81, 1, 21, 'done'), (92, 1, 83, 2, NULL, 'running');
                 INSERT INTO automation_run_value (id, run_step_id, direction, exit_id, name, kind) VALUES
                     (101, 91, 'out', 21, 'メモ', 'value'), (102, 92, 'out', NULL, '古い', 'value');"#,
            )
            .unwrap();

        run(&engine, &dir, steps_through(165), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 165);
        let conn = engine.conn();
        let wires: Vec<(i64, i64, i64)> = {
            let mut stmt =
                conn.prepare("SELECT id, from_port_id, to_port_id FROM automation_wire ORDER BY id").unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|r| r.unwrap()).collect()
        };
        assert_eq!(
            wires,
            vec![(71, 31, 32), (72, 32, 33), (73, 33, 34)],
            "into the action's way out, across the picture, out of the action — and the parted one went",
        );
        let copy = |id: i64, column: &str| -> String {
            conn.query_row(&format!("SELECT {column} FROM automation_run_def WHERE id = ?1"), [id], |r| r.get(0))
                .unwrap()
        };
        let exits: Vec<crate::model::RunDefExit> = serde_json::from_str(&copy(81, "exits")).unwrap();
        assert_eq!(exits[0].outs[0].id, 31, "from the live row");
        let ins: Vec<crate::model::RunDefIn> = serde_json::from_str(&copy(82, "ins")).unwrap();
        assert_eq!(ins[0].port.id, 34);
        assert_eq!(
            ins[0].from,
            vec![crate::model::RunDefSource { placement_id: 3, step_id: 11, exit_id: Some(21), port_id: 31 }],
        );
        let gone: Vec<crate::model::RunDefExit> = serde_json::from_str(&copy(83, "exits")).unwrap();
        assert!(gone[0].outs[0].id < 0, "the step is gone, so below zero");
        let values: Vec<(i64, i64, Option<i64>)> = {
            let mut stmt =
                conn.prepare("SELECT id, port_id, exit_id FROM automation_run_value ORDER BY id").unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|r| r.unwrap()).collect()
        };
        assert_eq!(
            values,
            vec![(101, 31, Some(21)), (102, gone[0].outs[0].id, Some(-1))],
            "a value on a step still running takes the way out its port hangs on",
        );
        for (table, column) in [
            ("automation_wire", "from_port_name"),
            ("automation_wire", "to_port_name"),
            ("automation_run_value", "name"),
        ] {
            let held: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name = ?2",
                    [table, column],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(held, 0, "{table}.{column} is gone");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v64 in full: what each step said is written onto every placement of its action, a step that said
    /// nothing is left with nobody chosen, an action placed nowhere carries its answer nowhere, and the
    /// two columns are gone from the step (`AMB-D-960`).
    #[test]
    fn a_step_s_agent_is_chosen_at_every_placement_of_its_action() {
        let dir = scratch("placement-step");
        let engine = store_at(&dir, 63);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'A');
                 INSERT INTO automation_action (id, project_id, name) VALUES (1, 1, '書く'), (2, 1, '誰も置かない');
                 INSERT INTO automation_action_step (id, action_id, name, agent, model) VALUES
                     (1, 1, '書く', 'claude', 'opus'),
                     (2, 1, '見直す', 'codex', NULL),
                     (3, 1, 'まだ', '', NULL),
                     (4, 2, '置かれない', 'claude', NULL);
                 INSERT INTO automation_placement (id, automation_id, action_id) VALUES (1, 1, 1), (2, 1, 1);",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let chosen: Vec<(i64, i64, String, Option<String>)> = {
            let conn = engine.conn();
            let mut stmt = conn
                .prepare(
                    "SELECT placement_id, step_id, agent, model FROM automation_placement_step \
                     ORDER BY placement_id, step_id",
                )
                .unwrap();
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
            rows.filter_map(|r| r.ok()).collect()
        };
        assert_eq!(
            chosen,
            vec![
                (1, 1, "claude".to_string(), Some("opus".to_string())),
                (1, 2, "codex".to_string(), None),
                (2, 1, "claude".to_string(), Some("opus".to_string())),
                (2, 2, "codex".to_string(), None),
            ],
            "both placements carry what each step said, and the step that said nothing has nobody"
        );
        let left: i64 = engine
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('automation_action_step') \
                 WHERE name IN ('agent', 'model')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(left, 0, "the step names no agent and no model any more");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v63 in full: a copy of a step in a run that can still open one carries the wires joined to each
    /// input — inside the action, and out across the automation to the step behind the far placement's
    /// way out — while a copy in an ended run, and an input a launch already resolved, are left.
    #[test]
    fn the_chain_copies_the_wires_into_a_run_that_can_still_open_a_step() {
        let dir = scratch("copy-the-wires");
        let engine = store_at(&dir, 62);
        engine
            .conn()
            .execute_batch(
                r#"INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'A');
                 INSERT INTO automation_action (id, project_id, name) VALUES (7, 1, '書く'), (8, 1, '直す');
                 INSERT INTO automation_action_step (id, action_id, name, agent) VALUES
                     (11, 7, '書く', 'claude'), (12, 8, '読む', 'claude'), (13, 8, '直す', 'claude');
                 INSERT INTO automation_placement (id, automation_id, action_id) VALUES (3, 1, 7), (4, 1, 8);
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name) VALUES
                     (21, 'step', 11, NULL), (25, 'action', 7, NULL), (22, 'step', 12, NULL);
                 INSERT INTO automation_edge (id, owner_kind, owner_id, from_id, exit_id, ends, exit_to_id) VALUES
                     (61, 'action', 7, 11, 21, 'exit', 25);
                 INSERT INTO automation_port (id, owner_kind, owner_id, direction, name, kind) VALUES
                     (31, 'exit', 21, 'out', 'メモ', 'value'), (32, 'exit', 25, 'out', 'メモ', 'value'),
                     (33, 'action', 8, 'in', '下書き', 'value'), (34, 'step', 13, 'in', '下書き', 'value'),
                     (35, 'exit', 22, 'out', '所見', 'value'), (36, 'step', 13, 'in', '所見', 'value'),
                     (37, 'step', 13, 'in', '済み', 'value');
                 INSERT INTO automation_wire (id, owner_kind, owner_id, from_id, from_exit_id, from_port_name, to_id, to_port_name) VALUES
                     (71, 'action', 7, 11, 21, 'メモ', 0, 'メモ'),
                     (72, 'automation', 1, 3, 25, 'メモ', 4, '下書き'),
                     (73, 'action', 8, 0, NULL, '下書き', 13, '下書き'),
                     (74, 'action', 8, 12, 22, '所見', 13, '所見');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES
                     (1, 1, 1, 'running'), (2, 1, 1, 'completed');
                 INSERT INTO automation_run_def (id, run_id, placement_id, step_id, name, agent, exits, ins, cfg) VALUES
                     (81, 1, 4, 13, '直す', 'claude', '[]',
                      '[{"name":"下書き","kind":"value","required":true},{"name":"所見","kind":"value","required":false},{"name":"済み","kind":"value","required":false,"from":[]}]', '[]'),
                     (82, 2, 4, 13, '直す', 'claude', '[]',
                      '[{"name":"下書き","kind":"value","required":true}]', '[]');"#,
            )
            .unwrap();

        // Stop at v147: v148 lets go of an ended run's copies, and the one in run 2 is read below.
        run(&engine, &dir, steps_through(147), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 147);
        let ins = |id: i64| -> Vec<crate::model::RunDefIn> {
            let json: String = engine
                .conn()
                .query_row("SELECT ins FROM automation_run_def WHERE id = ?1", [id], |r| r.get(0))
                .unwrap();
            serde_json::from_str(&json).expect("a copy reads back as today's shape")
        };
        // Keyed by the port rows from v65 on, which is the shape a copy reads back as today.
        let source = |placement_id, step_id, exit_id, port_id| crate::model::RunDefSource {
            placement_id,
            step_id,
            exit_id,
            port_id,
        };
        let running = ins(81);
        assert_eq!(
            running[0].from,
            vec![source(3, 11, Some(21), 31)],
            "across the automation, to the step behind the way out the far action leaves by",
        );
        assert_eq!(running[1].from, vec![source(4, 12, Some(22), 35)], "inside the action");
        assert!(running[2].from.is_empty(), "an input a launch resolved is left as it was");
        assert!(ins(82)[0].from.is_empty(), "an ended run is not given today's wires");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v61 in full: the column arrives empty on every run, a failure can then be marked as seen, and
    /// the mark is held to the shape every timestamp column has.
    #[test]
    fn a_failed_run_can_be_marked_as_seen_and_none_arrives_marked() {
        let dir = scratch("run-acknowledged");
        let engine = store_at(&dir, 60);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'A');
                 INSERT INTO automation_run (id, automation_id, project_id, status, stopped_reason) VALUES
                     (1, 1, 1, 'failed', 'crashed');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let seen: Option<String> = engine
            .conn()
            .query_row("SELECT acknowledged_at FROM automation_run WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(seen, None, "no failure arrives already seen");
        engine
            .conn()
            .execute("UPDATE automation_run SET acknowledged_at = '2026-09-23T00:00:00Z' WHERE id = 1", [])
            .expect("a time goes in");
        assert!(
            engine
                .conn()
                .execute("UPDATE automation_run SET acknowledged_at = 'yesterday' WHERE id = 1", [])
                .is_err(),
            "and anything else is refused"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v82: a mark already there is a person's — the app's button was the only way to set one — and
    /// a run nobody acknowledged arrives with nobody. The column takes the two facets and nothing else.
    #[test]
    fn a_mark_already_there_is_a_person_s() {
        let dir = scratch("run-acknowledged-by");
        let engine = store_at(&dir, 81);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'A');
                 INSERT INTO automation_run (id, automation_id, project_id, status, stopped_reason, acknowledged_at) VALUES
                     (1, 1, 1, 'failed', 'crashed', '2026-09-23T00:00:00Z'),
                     (2, 1, 1, 'failed', 'halted', NULL);",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let by = |id: i64| -> Option<String> {
            engine
                .conn()
                .query_row("SELECT acknowledged_by_kind FROM automation_run WHERE id = ?1", [id], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(by(1).as_deref(), Some("human"), "the button was a person's");
        assert_eq!(by(2), None, "nobody acknowledged this one");
        assert!(
            engine
                .conn()
                .execute("UPDATE automation_run SET acknowledged_by_kind = 'robot' WHERE id = 2", [])
                .is_err(),
            "only the two facets go in"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v83: every axis an upgrade brings in arrives without the setting — no task that could be
    /// reserved before waits after — and the column takes the two booleans and nothing else.
    #[test]
    fn every_axis_arrives_without_the_wait() {
        let dir = scratch("dimension-sequential");
        let engine = store_at(&dir, 82);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO dimension (id, project_id, name, cardinality, ordered, role, applies_to, order_key)
                     VALUES (1, 1, 'リリース', 'single', 1, 'closable', 'both', 'a0');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let on: bool = engine
            .conn()
            .query_row("SELECT sequential FROM dimension WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert!(!on, "an axis the store already had starts without it");
        assert!(
            engine.conn().execute("UPDATE dimension SET sequential = 2 WHERE id = 1", []).is_err(),
            "only the two booleans go in"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v94: an action a person wrote and every automation are saved as version 1, in the shape the model
    /// reads back and in the order the read side lists the rows; each placement on such an action stands
    /// on it, and a built-in gets no version and its placement stays on none.
    #[test]
    fn what_is_already_there_is_saved_as_version_one() {
        use crate::model::{
            AutomationCfg, AutomationCfgKind, AutomationEdge, AutomationExit, AutomationPlacement,
            AutomationPlacementStep, AutomationPort, AutomationStep, AutomationWire, StepScript,
        };
        let dir = scratch("version-one");
        let engine = store_at(&dir, 93);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation_action (id, project_id, name, created_at, updated_at) VALUES
                     (1, 1, 'review', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
                 INSERT INTO automation_action (id, name, builtin, created_at, updated_at) VALUES
                     (2, 'take', 'take', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
                 INSERT INTO automation_action_step (id, action_id, name, prompt, script_program, script_args,
                         script_timeout_minutes, interactive, order_key, created_at, updated_at) VALUES
                     (1, 1, 'run', '', '/bin/echo', '[\"hi\"]', 5, 1, 'a1', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'),
                     (2, 1, 'read', 'Read it.', NULL, '', NULL, 0, 'a0', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
                 UPDATE automation_action SET entry_step_id = 2 WHERE id = 1;
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name, order_key, created_at, updated_at) VALUES
                     (1, 'action', 1, 'done', 'a0', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'),
                     (2, 'step', 1, 'done', 'a0', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
                 INSERT INTO automation_port (id, owner_kind, owner_id, direction, name, kind, required, order_key,
                         created_at, updated_at) VALUES
                     (1, 'action', 1, 'in', 'task', 'value', 1, 'a0', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'),
                     (2, 'step', 2, 'in', 'task', 'value', 0, 'a0', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'),
                     (3, 'exit', 2, 'out', 'memo', 'file', 0, 'a0', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
                 INSERT INTO automation_cfg (id, owner_kind, owner_id, name, kind, required, order_key, created_at,
                         updated_at) VALUES
                     (1, 'action', 1, 'tasks', 'taskfilter', 1, 'a0', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
                 INSERT INTO automation_edge (id, owner_kind, owner_id, from_id, exit_id, to_id, ends, order_key,
                         created_at, updated_at) VALUES
                     (1, 'action', 1, 2, 2, 1, 'go', 'a0', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
                 INSERT INTO automation_wire (id, owner_kind, owner_id, from_id, from_exit_id, from_port_id, to_id,
                         to_port_id, created_at, updated_at) VALUES
                     (1, 'action', 1, 1, 2, 3, 2, 2, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
                 INSERT INTO automation (id, project_id, name, created_at, updated_at) VALUES
                     (1, 1, 'work', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
                 INSERT INTO automation_placement (id, automation_id, action_id, order_key, created_at, updated_at) VALUES
                     (1, 1, 2, 'a0', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'),
                     (2, 1, 1, 'a1', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
                 UPDATE automation SET entry_placement_id = 1 WHERE id = 1;
                 INSERT INTO automation_placement_step (id, placement_id, step_id, agent, created_at, updated_at) VALUES
                     (1, 2, 2, 'claude', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
                 INSERT INTO automation_cfg (id, owner_kind, owner_id, name, kind, required, value, order_key,
                         created_at, updated_at) VALUES
                     (2, 'placement', 2, 'folder', 'text', 1, '\"docs\"', 'a0', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
                 INSERT INTO automation_edge (id, owner_kind, owner_id, from_id, exit_id, to_id, ends, order_key,
                         created_at, updated_at) VALUES
                     (2, 'automation', 1, 2, 1, NULL, 'done', 'a0', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');",
            )
            .unwrap();

        // Stop at v131: v132 takes the automation's entry and the copy's mark away.
        run(&engine, &dir, steps_through(131), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 131);
        let conn = engine.conn();
        let saved: i64 =
            conn.query_row("SELECT COUNT(*) FROM automation_action_version", [], |r| r.get(0)).unwrap();
        assert_eq!(saved, 1, "the built-in gets no version");
        let action: (i64, Option<i64>, String, String, String, String, String, String) = conn
            .query_row(
                "SELECT version, entry_step_id, steps, exits, ports, cfgs, edges, wires \
                 FROM automation_action_version WHERE action_id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
            )
            .unwrap();
        assert_eq!((action.0, action.1), (1, Some(2)));
        let steps: Vec<AutomationStep> = serde_json::from_str(&action.2).unwrap();
        assert_eq!(steps.iter().map(|s| s.id).collect::<Vec<_>>(), [2, 1], "in display order");
        assert_eq!(steps[0].script, None);
        assert_eq!(
            steps[1].script,
            Some(StepScript { program: "/bin/echo".into(), args: vec!["hi".into()], timeout_minutes: 5 })
        );
        assert!(steps[1].interactive && !steps[0].interactive);
        let exits: Vec<AutomationExit> = serde_json::from_str(&action.3).unwrap();
        assert_eq!(exits.iter().map(|x| x.id).collect::<Vec<_>>(), [1, 2]);
        let ports: Vec<AutomationPort> = serde_json::from_str(&action.4).unwrap();
        assert_eq!(ports.iter().map(|p| p.id).collect::<Vec<_>>(), [1, 2, 3]);
        assert!(ports[0].required);
        let cfgs: Vec<AutomationCfg> = serde_json::from_str(&action.5).unwrap();
        assert_eq!(
            cfgs.iter().map(|c| (c.id, c.kind)).collect::<Vec<_>>(),
            [(1, AutomationCfgKind::TaskFilter)]
        );
        let edges: Vec<AutomationEdge> = serde_json::from_str(&action.6).unwrap();
        assert_eq!(edges.iter().map(|e| e.id).collect::<Vec<_>>(), [1]);
        let wires: Vec<AutomationWire> = serde_json::from_str(&action.7).unwrap();
        assert_eq!(wires.iter().map(|w| (w.id, w.from_exit_id)).collect::<Vec<_>>(), [(1, Some(2))]);

        let stands_on = |id: i64| -> Option<i64> {
            conn.query_row("SELECT version FROM automation_placement WHERE id = ?1", [id], |r| r.get(0)).unwrap()
        };
        assert_eq!(stands_on(1), None, "a built-in's placement stands on no saved version");
        assert_eq!(stands_on(2), Some(1));

        let automation: (i64, Option<i64>, String, String, String, String, String) = conn
            .query_row(
                "SELECT version, entry_placement_id, placements, cfgs, placement_steps, edges, wires \
                 FROM automation_version WHERE automation_id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            )
            .unwrap();
        assert_eq!((automation.0, automation.1), (1, Some(1)));
        let placements: Vec<AutomationPlacement> = serde_json::from_str(&automation.2).unwrap();
        assert_eq!(
            placements.iter().map(|p| (p.id, p.version)).collect::<Vec<_>>(),
            [(1, None), (2, Some(1))],
            "the copy carries the version each placement was pointed at"
        );
        let cfgs: Vec<AutomationCfg> = serde_json::from_str(&automation.3).unwrap();
        assert_eq!(
            cfgs.iter().map(|c| (c.id, c.value.clone())).collect::<Vec<_>>(),
            [(2, Some("\"docs\"".to_string()))]
        );
        let chosen: Vec<AutomationPlacementStep> = serde_json::from_str(&automation.4).unwrap();
        assert_eq!(chosen.iter().map(|c| c.id).collect::<Vec<_>>(), [1]);
        let edges: Vec<AutomationEdge> = serde_json::from_str(&automation.5).unwrap();
        assert_eq!(edges.iter().map(|e| e.id).collect::<Vec<_>>(), [2]);
        let wires: Vec<AutomationWire> = serde_json::from_str(&automation.6).unwrap();
        assert!(wires.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v93: every copy an upgrade brings in was taken from no saved version, the table of versions
    /// starts empty, and it takes one version per number per automation.
    #[test]
    fn every_copy_already_there_was_taken_from_no_saved_version() {
        let dir = scratch("automation-versions");
        let engine = store_at(&dir, 92);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'running');
                 INSERT INTO automation_run_def (id, run_id, name) VALUES (1, 1, 'review');",
            )
            .unwrap();

        run(&engine, &dir, steps_through(93), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 93, "the chain stopped where this test looks");
        let conn = engine.conn();
        let version: Option<i64> = conn
            .query_row("SELECT automation_version FROM automation_run_def WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, None);
        let saved: i64 = conn.query_row("SELECT COUNT(*) FROM automation_version", [], |r| r.get(0)).unwrap();
        assert_eq!(saved, 0, "no build before this one saved a version");
        conn.execute("INSERT INTO automation_version (automation_id, version) VALUES (1, 1)", []).unwrap();
        conn.execute("UPDATE automation_run_def SET automation_version = 1 WHERE id = 1", []).unwrap();
        assert!(
            conn.execute("INSERT INTO automation_version (automation_id, version) VALUES (1, 1)", []).is_err(),
            "one automation has one version under each number"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v92: every placement an upgrade brings in stands on no saved version, the table of versions
    /// starts empty, and it takes one version per number per action.
    #[test]
    fn every_placement_already_there_stands_on_no_saved_version() {
        let dir = scratch("action-versions");
        let engine = store_at(&dir, 91);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation_action (id, project_id, name) VALUES (1, 1, 'review');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_placement (id, automation_id, action_id) VALUES (1, 1, 1);",
            )
            .unwrap();

        run(&engine, &dir, steps_through(92), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 92, "the chain stopped where this test looks");
        let conn = engine.conn();
        let version: Option<i64> =
            conn.query_row("SELECT version FROM automation_placement WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(version, None);
        let saved: i64 =
            conn.query_row("SELECT COUNT(*) FROM automation_action_version", [], |r| r.get(0)).unwrap();
        assert_eq!(saved, 0, "no build before this one saved a version");
        conn.execute("INSERT INTO automation_action_version (action_id, version) VALUES (1, 1)", []).unwrap();
        conn.execute("UPDATE automation_placement SET version = 1 WHERE id = 1", []).unwrap();
        assert!(
            conn.execute("INSERT INTO automation_action_version (action_id, version) VALUES (1, 1)", []).is_err(),
            "one action has one version under each number"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The columns of `table` that carry a `REFERENCES`, by name.
    fn keyed_columns(engine: &StoreEngine, table: &str) -> Vec<String> {
        let conn = engine.conn();
        let mut stmt = conn.prepare("SELECT \"from\" FROM pragma_foreign_key_list(?1) ORDER BY \"from\"").unwrap();
        stmt.query_map([table], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap()
    }

    /// v91: the three columns lose their keys, and a run's copy keeps the placement and the step it was
    /// copied from after both are gone.
    #[test]
    fn a_run_s_copy_keeps_the_ids_it_was_copied_from() {
        let dir = scratch("run-def-plain-ids");
        let engine = store_at(&dir, 90);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_action (id, name) VALUES (1, 'review');
                 INSERT INTO automation_action_step (id, action_id, name, prompt) VALUES (1, 1, 'read', 'Read it.');
                 INSERT INTO automation_placement (id, automation_id, action_id) VALUES (1, 1, 1);
                 INSERT INTO automation_placement_step (id, placement_id, step_id, agent) VALUES (1, 1, 1, 'claude');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'running');
                 INSERT INTO automation_run_def (id, run_id, placement_id, step_id, name, agent) VALUES
                     (1, 1, 1, 1, 'read', 'claude');",
            )
            .unwrap();

        run(&engine, &dir, steps_through(165), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 165);
        assert_eq!(keyed_columns(&engine, "automation_run_def"), ["run_id"]);
        assert_eq!(keyed_columns(&engine, "automation_placement_step"), ["placement_id"]);
        engine
            .conn()
            .execute_batch(
                "DELETE FROM automation_action_step WHERE id = 1;
                 DELETE FROM automation_placement_step WHERE id = 1;
                 DELETE FROM automation_placement WHERE id = 1;",
            )
            .unwrap();
        let ids: (Option<i64>, Option<i64>) = engine
            .conn()
            .query_row("SELECT placement_id, step_id FROM automation_run_def WHERE id = 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(ids, (Some(1), Some(1)));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v91 on a store from before v53 and v54: `placement_id` was appended by v53's `ALTER TABLE` and
    /// `step_id` names its parent as v54's `RENAME TO` wrote it back, quoted. Both are still found.
    #[test]
    fn a_run_s_copy_from_before_the_step_was_renamed_loses_its_keys_too() {
        let dir = scratch("run-def-plain-ids-renamed");
        let engine = store_at(&dir, 52);

        run(&engine, &dir, steps_through(165), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 165);
        assert_eq!(keyed_columns(&engine, "automation_run_def"), ["run_id"]);
        assert_eq!(keyed_columns(&engine, "automation_placement_step"), ["placement_id"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v96: each step already run keeps both its tails in the one column, stdout's first, and a step with
    /// none keeps none.
    #[test]
    fn the_two_tails_of_a_step_already_run_are_put_together() {
        let dir = scratch("step-tails-together");
        let engine = store_at(&dir, 95);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'running');
                 INSERT INTO automation_run_def (id, run_id, name, agent) VALUES (1, 1, 'read', 'claude');
                 INSERT INTO automation_run_step (id, run_id, run_def_id, seq, report, status, stdout_tail, stderr_tail)
                 VALUES
                     (1, 1, 1, 1, 'Read it.', 'done', '', ''),
                     (2, 1, 1, 2, 'Ran it.', 'done', 'ok\n', 'no tests to run\n'),
                     (3, 1, 1, 3, 'Ran it.', 'done', 'ok', 'failed'),
                     (4, 1, 1, 4, 'Ran it.', 'done', '', 'failed\n');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let left: i64 = engine
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('automation_run_step')
                  WHERE name IN ('stdout_tail', 'stderr_tail')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(left, 0, "the two columns are gone");
        let mut stmt = engine.conn().prepare("SELECT output_tail FROM automation_run_step ORDER BY id").unwrap();
        let tails: Vec<String> = stmt.query_map([], |r| r.get(0)).unwrap().map(|v| v.unwrap()).collect();
        assert_eq!(tails, ["", "ok\nno tests to run\n", "ok\nfailed", "failed\n"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v90: every step already run that an upgrade brings in has empty tails, and the two columns take
    /// a tail once one is written.
    #[test]
    fn every_step_already_run_has_no_tails() {
        let dir = scratch("step-tails");
        let engine = store_at(&dir, 89);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'running');
                 INSERT INTO automation_run_def (id, run_id, name, agent) VALUES (1, 1, 'read', 'claude');
                 INSERT INTO automation_run_step (id, run_id, run_def_id, seq, report, status) VALUES
                     (1, 1, 1, 1, 'Read it.', 'done');",
            )
            .unwrap();

        // Stop at v90: v96 puts the two into one.
        run(&engine, &dir, steps_through(90), &mut crate::progress::ignore).unwrap();

        let tails: (String, String) = engine
            .conn()
            .query_row(
                "SELECT stdout_tail, stderr_tail FROM automation_run_step WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(tails, (String::new(), String::new()));
        engine
            .conn()
            .execute(
                "UPDATE automation_run_step SET stdout_tail = 'ok', stderr_tail = 'no tests to run' WHERE id = 1",
                [],
            )
            .unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v89: every step and every run's copy of one an upgrade brings in is not a script, and the three
    /// columns take a script once one is written.
    #[test]
    fn every_step_already_written_is_not_a_script() {
        let dir = scratch("step-script");
        let engine = store_at(&dir, 88);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'running');
                 INSERT INTO automation_action (id, name) VALUES (1, 'review');
                 INSERT INTO automation_action_step (id, action_id, name, prompt) VALUES (1, 1, 'read', 'Read it.');
                 INSERT INTO automation_run_def (id, run_id, name, agent) VALUES (1, 1, 'read', 'claude');",
            )
            .unwrap();

        run(&engine, &dir, steps_through(165), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 165);
        for table in ["automation_action_step", "automation_run_def"] {
            let (program, args, timeout): (Option<String>, String, Option<i64>) = engine
                .conn()
                .query_row(
                    &format!(
                        "SELECT script_program, script_args, script_timeout_minutes FROM {table} WHERE id = 1"
                    ),
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!((program, args.as_str(), timeout), (None, "", None), "{table}");
            engine
                .conn()
                .execute(
                    &format!(
                        "UPDATE {table} SET script_program = '/usr/bin/env', script_args = '[\"true\"]', \
                         script_timeout_minutes = 30 WHERE id = 1"
                    ),
                    [],
                )
                .unwrap();
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v88: every run an upgrade brings in paused is paused at the end of an action — the pause that goes
    /// on from the snapshot it has — and every other run is paused at neither.
    #[test]
    fn every_run_already_paused_is_paused_at_the_end_of_an_action() {
        let dir = scratch("pause-kind");
        let engine = store_at(&dir, 87);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES
                     (1, 1, 1, 'running'), (2, 1, 1, 'paused'), (3, 1, 1, 'completed');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let mut stmt = engine.conn().prepare("SELECT pause_kind FROM automation_run ORDER BY id").unwrap();
        let kinds: Vec<Option<String>> =
            stmt.query_map([], |r| r.get::<_, Option<String>>(0)).unwrap().map(|v| v.unwrap()).collect();
        assert_eq!(kinds, vec![None, Some("end_of_action".to_string()), None]);
        assert!(
            engine.conn().execute("UPDATE automation_run SET pause_kind = 'later' WHERE id = 2", []).is_err(),
            "only the two pauses go in"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v87: every run an upgrade brings in arrives asked for nothing — no build before this one could ask
    /// a run to pause before its next task.
    #[test]
    fn every_run_already_written_is_not_asked_to_pause_before_its_next_task() {
        let dir = scratch("pause-before-next-task");
        let engine = store_at(&dir, 86);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_run (id, automation_id, project_id, status, pause_requested) VALUES
                     (1, 1, 1, 'running', 1), (2, 1, 1, 'paused', 0);",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let mut stmt =
            engine.conn().prepare("SELECT pause_before_next_task FROM automation_run ORDER BY id").unwrap();
        let asked: Vec<bool> = stmt.query_map([], |r| r.get::<_, bool>(0)).unwrap().map(|v| v.unwrap()).collect();
        assert_eq!(asked, vec![false, false]);
        assert!(
            engine.conn().execute("UPDATE automation_run SET pause_before_next_task = 2 WHERE id = 1", []).is_err(),
            "only the two booleans go in"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v86: every action an upgrade brings in arrives finished — no build before this one made an action
    /// that was still being written.
    #[test]
    fn every_action_already_written_is_finished() {
        let dir = scratch("action-draft");
        let engine = store_at(&dir, 85);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO automation_action (id, name, builtin, builtin_version) VALUES \
                     (1, 'worktree を切る', 'cut_worktree', 1), (2, 'mine', NULL, NULL);",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let mut stmt = engine.conn().prepare("SELECT draft FROM automation_action ORDER BY id").unwrap();
        let drafts: Vec<bool> = stmt.query_map([], |r| r.get::<_, bool>(0)).unwrap().map(|v| v.unwrap()).collect();
        assert_eq!(drafts, vec![false, false]);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v97: every automation already written allows concurrent runs, and the column holds nothing but
    /// `0` and `1`.
    #[test]
    fn every_automation_already_written_allows_concurrent_runs() {
        let dir = scratch("allow-concurrent-runs");
        let engine = store_at(&dir, 96);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'cut'), (2, 1, 'take');",
            )
            .unwrap();

        // Stop at v97: v98 takes the column away again, for `max_concurrent_runs`.
        run(&engine, &dir, steps_through(97), &mut crate::progress::ignore).unwrap();

        let mut stmt =
            engine.conn().prepare("SELECT allow_concurrent_runs FROM automation ORDER BY id").unwrap();
        let flags: Vec<bool> = stmt.query_map([], |r| r.get::<_, bool>(0)).unwrap().map(|v| v.unwrap()).collect();
        assert_eq!(flags, vec![true, true]);
        let refused =
            engine.conn().execute("UPDATE automation SET allow_concurrent_runs = 2 WHERE id = 1", []);
        assert!(refused.is_err(), "the column admits only 0 and 1");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v98: an automation that allowed concurrent runs has no limit, one that refused them a limit of
    /// one, and the flag is gone. The new column admits `NULL` and anything from 1 up, never `0`.
    #[test]
    fn the_flag_on_concurrent_runs_becomes_a_limit() {
        let dir = scratch("max-concurrent-runs");
        let engine = store_at(&dir, 97);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name, allow_concurrent_runs) VALUES
                     (1, 1, 'cut', 1), (2, 1, 'take', 0);",
            )
            .unwrap();

        // Stop at v98: v106 gives every automation with no limit the default.
        run(&engine, &dir, steps_through(98), &mut crate::progress::ignore).unwrap();

        let mut stmt =
            engine.conn().prepare("SELECT max_concurrent_runs FROM automation ORDER BY id").unwrap();
        let limits: Vec<Option<i64>> =
            stmt.query_map([], |r| r.get::<_, Option<i64>>(0)).unwrap().map(|v| v.unwrap()).collect();
        assert_eq!(limits, vec![None, Some(1)]);
        let flags: i64 = engine
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('automation') WHERE name = 'allow_concurrent_runs'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(flags, 0, "the flag is gone");
        let refused = engine.conn().execute("UPDATE automation SET max_concurrent_runs = 0 WHERE id = 1", []);
        assert!(refused.is_err(), "the column does not admit 0");
        engine.conn().execute("UPDATE automation SET max_concurrent_runs = 3 WHERE id = 1", []).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v99: a task already carrying a day keeps it, and the instant beside it is refused until the day
    /// is emptied.
    #[test]
    fn a_task_date_takes_an_instant_only_in_place_of_its_day() {
        let dir = scratch("task-date-instant");
        let engine = store_at(&dir, 98);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO task (id, title, start_on, due_on) VALUES (1, 'a', '2026-10-23', '2026-10-24');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let (due_on, due_at): (Option<String>, Option<String>) = engine
            .conn()
            .query_row("SELECT due_on, due_at FROM task WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!((due_on.as_deref(), due_at), (Some("2026-10-24"), None), "a day stays a day");
        let refused =
            engine.conn().execute("UPDATE task SET due_at = '2026-10-24T08:00:00Z' WHERE id = 1", []);
        assert!(refused.is_err(), "an instant beside the day is refused");
        engine
            .conn()
            .execute("UPDATE task SET due_on = NULL, due_at = '2026-10-24T08:00:00Z' WHERE id = 1", [])
            .unwrap();
        let refused =
            engine.conn().execute("UPDATE task SET start_at = '2026-10-23T08:00:00Z' WHERE id = 1", []);
        assert!(refused.is_err(), "the start pair is held the same way");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v100: an action and a version saved before the step are off, and either can be turned on.
    #[test]
    fn an_action_written_before_v100_runs_side_by_side() {
        let dir = scratch("action-one-at-a-time");
        let engine = store_at(&dir, 99);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO automation_action (id, name) VALUES (1, 'a');
                 INSERT INTO automation_action_version (action_id, version, steps, exits, ports, cfgs, edges, wires)
                 VALUES (1, 1, '[]', '[]', '[]', '[]', '[]', '[]');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let (action, version): (bool, bool) = engine
            .conn()
            .query_row(
                "SELECT a.one_at_a_time, v.one_at_a_time FROM automation_action a \
                 JOIN automation_action_version v ON v.action_id = a.id WHERE a.id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((action, version), (false, false), "both start off");
        engine.conn().execute("UPDATE automation_action SET one_at_a_time = 1 WHERE id = 1", []).unwrap();
        let refused = engine.conn().execute("UPDATE automation_action_version SET one_at_a_time = 2", []);
        assert!(refused.is_err(), "only 0 and 1");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v101: a run's copy written before the step names no action and is off, and both can be written.
    #[test]
    fn a_run_copy_written_before_v101_names_no_action() {
        let dir = scratch("run-def-action");
        let engine = store_at(&dir, 100);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'running');
                 INSERT INTO automation_run_def (id, run_id, placement_id, name) VALUES (1, 1, 7, 'one');",
            )
            .unwrap();

        run(&engine, &dir, steps_through(165), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 165);
        let (action, one): (Option<i64>, bool) = engine
            .conn()
            .query_row("SELECT action_id, one_at_a_time FROM automation_run_def WHERE id = 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((action, one), (None, false), "not filled in from the placement");
        engine
            .conn()
            .execute("UPDATE automation_run_def SET action_id = 9, one_at_a_time = 1 WHERE id = 1", [])
            .unwrap();
        let refused = engine.conn().execute("UPDATE automation_run_def SET one_at_a_time = 2", []);
        assert!(refused.is_err(), "only 0 and 1");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v102: a version saved before the step holds no role, and an automation can be given one.
    #[test]
    fn a_version_saved_before_v102_holds_no_role() {
        let dir = scratch("automation-role");
        let engine = store_at(&dir, 101);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_version (automation_id, version, placements, cfgs, placement_steps, edges, wires)
                 VALUES (1, 1, '[]', '[]', '[]', '[]', '[]');",
            )
            .unwrap();

        // Stop at v102: v127 gives every automation with no role one.
        run(&engine, &dir, steps_through(102), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 102);
        let roles: String = engine
            .conn()
            .query_row("SELECT roles FROM automation_version WHERE automation_id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(roles, "[]");
        let made: i64 =
            engine.conn().query_row("SELECT COUNT(*) FROM automation_role", [], |r| r.get(0)).unwrap();
        assert_eq!(made, 0, "no automation is given a role it did not have");
        engine
            .conn()
            .execute(
                "INSERT INTO automation_role (automation_id, name, agent) VALUES (1, 'さくら', 'claude')",
                [],
            )
            .unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v103: a task written before the step names no role, and can be given one of its project's.
    #[test]
    fn a_task_written_before_v103_names_no_role() {
        let dir = scratch("task-role");
        let engine = store_at(&dir, 102);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO task (id, title, project_id) VALUES (1, 'old', 1);
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_role (id, automation_id, name) VALUES (1, 1, 'さくら');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let role: Option<i64> =
            engine.conn().query_row("SELECT role_id FROM task WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(role, None, "no task is given a role it was not given");
        engine.conn().execute("UPDATE task SET role_id = 1 WHERE id = 1", []).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v104: an automation written before the step has nobody to file a failed round to, and can be
    /// given a person or one of its roles.
    #[test]
    fn an_automation_written_before_v104_files_failures_nowhere() {
        let dir = scratch("automation-failures-to");
        let engine = store_at(&dir, 103);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_role (id, automation_id, name) VALUES (1, 1, 'さくら');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let (kind, role): (Option<String>, Option<i64>) = engine
            .conn()
            .query_row("SELECT failures_to_kind, failures_to_role_id FROM automation WHERE id = 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((kind, role), (None, None), "nobody is named for an automation that named nobody");
        let refused = engine.conn().execute("UPDATE automation SET failures_to_kind = 'team' WHERE id = 1", []);
        assert!(refused.is_err(), "only a person or a role");
        engine
            .conn()
            .execute("UPDATE automation SET failures_to_kind = 'role', failures_to_role_id = 1 WHERE id = 1", [])
            .unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v105: an automation written before the step is kept only to be written out, and one added after
    /// it is not.
    #[test]
    fn an_automation_written_before_v105_is_kept_for_export_only() {
        let dir = scratch("automation-export-only");
        let engine = store_at(&dir, 104);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let marked = |id: i64| -> bool {
            engine
                .conn()
                .query_row("SELECT export_only FROM automation WHERE id = ?1", [id], |r| r.get(0))
                .unwrap()
        };
        assert!(marked(1), "an automation that was there is kept for export");
        engine.conn().execute("INSERT INTO automation (id, project_id, name) VALUES (2, 1, 'new')", []).unwrap();
        assert!(!marked(2), "one added after is not");
        let refused = engine.conn().execute("UPDATE automation SET export_only = 2 WHERE id = 1", []);
        assert!(refused.is_err(), "only 0 or 1");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v106: an automation with no limit is given one, one set past the cap is brought down to it, and
    /// one within it keeps its number. The column then admits only 1 to 4, and a row added after is 1.
    #[test]
    fn the_runs_side_by_side_are_capped() {
        let dir = scratch("max-concurrent-runs-capped");
        let engine = store_at(&dir, 105);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name, max_concurrent_runs) VALUES
                     (1, 1, 'none', NULL), (2, 1, 'two', 2), (3, 1, 'many', 9);",
            )
            .unwrap();

        // Stop at v106: v123 takes the column away, for the roles' headcount.
        run(&engine, &dir, steps_through(106), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 106);
        let limit = |id: i64| -> i64 {
            engine
                .conn()
                .query_row("SELECT max_concurrent_runs FROM automation WHERE id = ?1", [id], |r| r.get(0))
                .unwrap()
        };
        assert_eq!((limit(1), limit(2), limit(3)), (1, 2, 4));
        let kept: i64 = engine
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('automation') WHERE name = 'max_concurrent_runs_kept'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kept, 0, "the column the numbers were kept in is gone");
        engine.conn().execute("INSERT INTO automation (id, project_id, name) VALUES (4, 1, 'new')", []).unwrap();
        assert_eq!(limit(4), 1, "one added after is 1");
        for wrong in ["NULL", "0", "5"] {
            let refused =
                engine.conn().execute(&format!("UPDATE automation SET max_concurrent_runs = {wrong} WHERE id = 1"), []);
            assert!(refused.is_err(), "{wrong} is refused");
        }
        engine.conn().execute("UPDATE automation SET max_concurrent_runs = 4 WHERE id = 1", []).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v107: an automation written before the step has no trigger, and the columns admit only the
    /// kinds declared and an instant.
    #[test]
    fn an_automation_written_before_v107_has_no_trigger() {
        let dir = scratch("automation-trigger");
        let engine = store_at(&dir, 106);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');",
            )
            .unwrap();

        run(&engine, &dir, steps_through(107), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 107);
        let (when, next): (Option<String>, Option<String>) = engine
            .conn()
            .query_row("SELECT trigger_when_kind, trigger_next_at FROM automation WHERE id = 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((when, next), (None, None), "no automation had a trigger before");
        for wrong in [
            "trigger_when_kind = 'hourly'",
            "trigger_task_kind = 'weekly'",
            "trigger_next_at = 'tomorrow'",
        ] {
            let refused = engine.conn().execute(&format!("UPDATE automation SET {wrong} WHERE id = 1"), []);
            assert!(refused.is_err(), "{wrong} is refused");
        }
        engine
            .conn()
            .execute(
                "UPDATE automation SET trigger_when_kind = 'every', trigger_every_minutes = 60, \
                 trigger_task_kind = 'fixed', trigger_task_title = 'look', trigger_task_notes = '', \
                 trigger_next_at = '2026-11-07T00:00:00Z' WHERE id = 1",
                [],
            )
            .unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v108: a trigger written before the step keeps its kind, and the column admits `idle` beside
    /// `every` and nothing else.
    #[test]
    fn a_trigger_written_before_v108_keeps_its_kind_and_idle_is_admitted() {
        let dir = scratch("automation-trigger-idle");
        let engine = store_at(&dir, 107);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name, trigger_when_kind, trigger_every_minutes, \
                     trigger_task_kind, trigger_task_title, trigger_task_notes, trigger_next_at) \
                     VALUES (1, 1, 'work', 'every', 60, 'fixed', 'look', '', '2026-11-07T00:00:00Z');
                 INSERT INTO automation (id, project_id, name) VALUES (2, 1, 'rest');",
            )
            .unwrap();

        run(&engine, &dir, steps_through(108), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 108);
        let kinds: Vec<(Option<String>, Option<i64>)> = engine
            .conn()
            .prepare("SELECT trigger_when_kind, trigger_every_minutes FROM automation ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(kinds, vec![(Some("every".into()), Some(60)), (None, None)], "every row keeps what it had");
        let refused = engine.conn().execute("UPDATE automation SET trigger_when_kind = 'hourly' WHERE id = 1", []);
        assert!(refused.is_err(), "a kind not declared is refused");
        engine
            .conn()
            .execute(
                "UPDATE automation SET trigger_when_kind = 'idle', trigger_every_minutes = NULL WHERE id = 1",
                [],
            )
            .unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v117: a step written before the step, and a run's copy of one, say nothing of how long it is
    /// expected to take, and both columns take a number afterwards.
    #[test]
    fn a_step_written_before_v117_says_nothing_of_how_long_it_takes() {
        let dir = scratch("step-expected-minutes");
        let engine = store_at(&dir, 116);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation_action (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_action_step (id, action_id, name) VALUES (1, 1, 'write');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_run (id, automation_id, project_id) VALUES (1, 1, 1);
                 INSERT INTO automation_run_def (id, run_id, name) VALUES (1, 1, 'write');",
            )
            .unwrap();

        run(&engine, &dir, steps_through(165), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 165);
        for table in ["automation_action_step", "automation_run_def"] {
            let expected: Option<i64> = engine
                .conn()
                .query_row(&format!("SELECT expected_minutes FROM {table} WHERE id = 1"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(expected, None, "{table}: nobody said how long a step takes before");
            engine.conn().execute(&format!("UPDATE {table} SET expected_minutes = 20 WHERE id = 1"), []).unwrap();
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v119: the trigger an automation had becomes its first `automation_trigger` row, asked and with
    /// nothing filed, an automation with none gets no row, and the `automation.trigger_*` columns are gone.
    #[test]
    fn a_trigger_written_before_v119_becomes_the_first_row_of_its_automation() {
        let dir = scratch("automation-trigger-table");
        let engine = store_at(&dir, 118);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name, updated_at) VALUES (1, 1, 'work', '2026-11-01T00:00:00Z');
                 INSERT INTO automation_role (id, automation_id, name) VALUES (1, 1, 'reviewer');
                 UPDATE automation SET trigger_when_kind = 'tasks', trigger_condition_filter = 'status:todo', \
                     trigger_condition_below = 3, trigger_script_program = '/usr/local/bin/judge', \
                     trigger_script_args = '[\"-v\"]', trigger_script_timeout_minutes = 30, \
                     trigger_task_kind = 'fixed', trigger_task_title = 'look', trigger_task_notes = 'notes', \
                     trigger_name = 'every hour', trigger_role_id = 1, \
                     trigger_next_at = '2026-11-07T00:00:00Z' WHERE id = 1;
                 INSERT INTO automation (id, project_id, name) VALUES (2, 1, 'still');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let count: i64 = engine.conn().query_row("SELECT COUNT(*) FROM automation_trigger", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 1, "the one trigger there is moved, and the automation with none gets no row");
        let moved: String = engine
            .conn()
            .query_row(
                "SELECT automation_id || ' ' || enabled || ' ' || name || ' ' || role_id || ' ' || when_kind || ' ' \
                     || condition_filter || ' ' || condition_below || ' ' || script_program || ' ' || script_args \
                     || ' ' || script_timeout_minutes || ' ' || task_kind || ' ' || task_title || ' ' || task_notes \
                     || ' ' || next_at || ' ' || COALESCE(last_filed_at, '-') || ' ' || order_key || ' ' || created_at \
                 FROM automation_trigger",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            moved,
            "1 1 every hour 1 tasks status:todo 3 /usr/local/bin/judge [\"-v\"] 30 fixed look notes \
             2026-11-07T00:00:00Z - m 2026-11-01T00:00:00Z",
            "under the same answers, asked, with nothing filed, dated from when its automation was last written",
        );
        assert!(
            !column_names(&engine.conn().unchecked_transaction().unwrap(), "automation")
                .unwrap()
                .iter()
                .any(|c| c.starts_with("trigger_")),
            "the automation holds no trigger of its own any more",
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v109: an automation written before the step is not stopped, and the column admits only 0 or 1.
    #[test]
    fn an_automation_written_before_v109_is_not_stopped() {
        let dir = scratch("automation-stopped");
        let engine = store_at(&dir, 108);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let stopped: bool =
            engine.conn().query_row("SELECT stopped FROM automation WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert!(!stopped, "nobody could stop an automation before");
        let refused = engine.conn().execute("UPDATE automation SET stopped = 2 WHERE id = 1", []);
        assert!(refused.is_err(), "only 0 or 1");
        engine.conn().execute("UPDATE automation SET stopped = 1 WHERE id = 1", []).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v110: a run launched before the step starts no role's round from any copy, and none of its
    /// rounds was worked under a role.
    #[test]
    fn a_run_launched_before_v110_goes_round_by_no_role() {
        let dir = scratch("run-roles");
        let engine = store_at(&dir, 109);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'running');
                 INSERT INTO automation_run_def (id, run_id, name, prompt) VALUES (1, 1, 'one', 'p');
                 INSERT INTO automation_run_task (id, run_id, seq) VALUES (1, 1, 1);",
            )
            .unwrap();

        run(&engine, &dir, steps_through(165), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 165);
        let roles: String =
            engine.conn().query_row("SELECT roles FROM automation_run_def WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(roles, "[]", "no copy starts a role's round");
        let role: Option<i64> =
            engine.conn().query_row("SELECT role_id FROM automation_run_task WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(role, None, "no round was worked under a role");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v118: a run written before the step passed no task to another role, and a round can record one.
    #[test]
    fn a_run_written_before_v118_passed_nothing_on() {
        let dir = scratch("run-pass");
        let engine = store_at(&dir, 117);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO task (id, title, status, project_id) VALUES (1, 'work', 'done', 1), (2, 'test', 'todo', 1);
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_role (id, automation_id, name) VALUES (1, 1, 'Alice'), (2, 1, 'Bob');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'completed');
                 INSERT INTO automation_run_task (id, run_id, seq, task_id, role_id) VALUES (1, 1, 1, 1, 1);",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let passed: i64 =
            engine.conn().query_row("SELECT COUNT(*) FROM automation_run_pass", [], |r| r.get(0)).unwrap();
        assert_eq!(passed, 0, "no round passed a task on before");
        engine
            .conn()
            .execute(
                "INSERT INTO automation_run_pass (run_id, run_task_id, to_role_id, task_id) VALUES (1, 1, 2, 2)",
                [],
            )
            .unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v121: a task passed on before the step names no spot, and a pass can name the one that filed it.
    #[test]
    fn a_pass_written_before_v121_names_no_spot() {
        let dir = scratch("run-pass-spot");
        let engine = store_at(&dir, 120);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO task (id, title, status, project_id) VALUES (1, 'work', 'done', 1), (2, 'test', 'todo', 1);
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_role (id, automation_id, name) VALUES (1, 1, 'Alice'), (2, 1, 'Bob');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'completed');
                 INSERT INTO automation_run_task (id, run_id, seq, task_id, role_id) VALUES (1, 1, 1, 1, 1);
                 INSERT INTO automation_run_pass (id, run_id, run_task_id, to_role_id, task_id) VALUES (1, 1, 1, 2, 2);",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let spot: Option<i64> = engine
            .conn()
            .query_row("SELECT placement_id FROM automation_run_pass WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(spot, None, "a pass from before names no spot");
        engine
            .conn()
            .execute(
                "INSERT INTO automation_run_pass (run_id, run_task_id, to_role_id, task_id, placement_id) \
                 VALUES (1, 1, 2, 2, 7)",
                [],
            )
            .unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v126: a step written before the step kept no exit code, and a step can keep one.
    #[test]
    fn a_step_written_before_v126_kept_no_exit_code() {
        let dir = scratch("run-step-exit-code");
        let engine = store_at(&dir, 125);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'failed');
                 INSERT INTO automation_run_def (id, run_id, name, prompt) VALUES (1, 1, 'one', 'p');
                 INSERT INTO automation_run_step (id, run_id, run_def_id, seq, status) VALUES (1, 1, 1, 1, 'failed');",
            )
            .unwrap();

        // Stop at v147: v148 lets go of an ended run's steps, and this one is in a failed run.
        run(&engine, &dir, steps_through(147), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 147);
        let code: Option<i64> = engine
            .conn()
            .query_row("SELECT exit_code FROM automation_run_step WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(code, None, "a step from before kept no exit code");
        engine.conn().execute("UPDATE automation_run_step SET exit_code = 1 WHERE id = 1", []).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v113: an automation written before the step is not waiting for a task, and the column admits only
    /// an instant.
    #[test]
    fn an_automation_written_before_v113_is_not_waiting_for_a_task() {
        let dir = scratch("automation-waits-for-task");
        let engine = store_at(&dir, 112);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');",
            )
            .unwrap();

        run(&engine, &dir, steps_through(133), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 133);
        let since: Option<String> = engine
            .conn()
            .query_row("SELECT waits_for_task_since FROM automation WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(since, None, "no automation was waiting before");
        let refused =
            engine.conn().execute("UPDATE automation SET waits_for_task_since = 'tomorrow' WHERE id = 1", []);
        assert!(refused.is_err(), "only an instant is admitted");
        engine
            .conn()
            .execute("UPDATE automation SET waits_for_task_since = '2026-11-07T00:00:00Z' WHERE id = 1", [])
            .unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v135: the wait for a task is dropped from the automation, one that was waiting arrives with the
    /// rest of its row as it was, and its launch standing stays open.
    #[test]
    fn an_automation_that_was_waiting_for_a_task_loses_the_wait() {
        let dir = scratch("automation-wait-dropped");
        let engine = store_at(&dir, 134);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name, waits_for_task_since) \
                   VALUES (1, 1, 'work', '2026-11-07T00:00:00Z');
                 INSERT INTO automation_launch (id, automation_id, project_id, status) VALUES (1, 1, 1, 'running');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        assert!(
            !column_names(&engine.conn().unchecked_transaction().unwrap(), "automation")
                .unwrap()
                .iter()
                .any(|c| c == "waits_for_task_since"),
            "the automation holds no wait of its own any more",
        );
        let name: String =
            engine.conn().query_row("SELECT name FROM automation WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(name, "work");
        let status: String =
            engine.conn().query_row("SELECT status FROM automation_launch WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(status, "running", "the launch stands");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v120: each run under way is given a launch of its own, running or paused as it is, and a run that
    /// is over is left in none.
    #[test]
    fn each_run_under_way_before_v120_is_a_launch_of_its_own() {
        let dir = scratch("automation-launch");
        let engine = store_at(&dir, 119);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_run (id, automation_id, project_id, status, started_by_kind) VALUES
                     (1, 1, 1, 'running', 'human'), (2, 1, 1, 'paused', NULL), (3, 1, 1, 'completed', 'human');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let launch_of = |run: i64| -> Option<(String, i64, i64, Option<String>)> {
            engine
                .conn()
                .query_row(
                    "SELECT l.status, l.automation_id, l.project_id, l.started_by_kind \
                     FROM automation_run r JOIN automation_launch l ON l.id = r.launch_id WHERE r.id = ?1",
                    [run],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
                .unwrap()
        };
        assert_eq!(launch_of(1), Some(("running".into(), 1, 1, Some("human".into()))));
        assert_eq!(launch_of(2), Some(("paused".into(), 1, 1, None)));
        assert_eq!(launch_of(3), None, "a run that is over is in no launch");
        let launches: i64 =
            engine.conn().query_row("SELECT COUNT(*) FROM automation_launch", [], |r| r.get(0)).unwrap();
        assert_eq!(launches, 2, "one launch per run under way");
        let refused = engine.conn().execute("UPDATE automation_launch SET status = 'waiting' WHERE id = 1", []);
        assert!(refused.is_err(), "only running, paused and ended are admitted");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v124: every task already written says it was filed in no step, and the new column takes a step
    /// execution from then on.
    #[test]
    fn a_task_written_before_v124_was_filed_in_no_step() {
        let dir = scratch("task-made-in-run-step");
        let engine = store_at(&dir, 123);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO task (id, title, project_id) VALUES (1, 'look', 1);",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let step = |engine: &StoreEngine| -> Option<i64> {
            engine.conn().query_row("SELECT made_in_run_step_id FROM task WHERE id = 1", [], |r| r.get(0)).unwrap()
        };
        assert_eq!(step(&engine), None, "no task said which step filed it before");
        let tasks: i64 = engine.conn().query_row("SELECT COUNT(*) FROM task", [], |r| r.get(0)).unwrap();
        assert_eq!(tasks, 1, "the task is kept as it was");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v122: every trigger already written counts its condition's tasks whatever their role, as it did,
    /// and the new column takes a role of the automation from then on.
    #[test]
    fn a_condition_written_before_v122_counts_every_role() {
        let dir = scratch("automation-trigger-condition-role");
        let engine = store_at(&dir, 121);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_role (id, automation_id, name) VALUES (1, 1, 'reviewer');
                 INSERT INTO automation_trigger (id, automation_id, enabled, when_kind, condition_filter, \
                     condition_below, task_kind, task_title, task_notes, next_at, order_key) \
                 VALUES (1, 1, 1, 'tasks', 'status:todo', 3, 'fixed', 'look', '', '2026-11-07T00:00:00Z', 'm');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let role = |engine: &StoreEngine| -> Option<i64> {
            engine.conn().query_row("SELECT condition_role_id FROM automation_trigger WHERE id = 1", [], |r| r.get(0)).unwrap()
        };
        assert_eq!(role(&engine), None, "no condition named a role before");
        engine.conn().execute("UPDATE automation_trigger SET condition_role_id = 1 WHERE id = 1", []).unwrap();
        assert_eq!(role(&engine), Some(1));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v123: every role already there, and every role a saved version holds, is one; a version that
    /// holds no role is left as it was; the draft still reads as its newest version; and the most runs
    /// an automation had going at once is gone.
    #[test]
    fn every_role_written_before_v123_is_one() {
        let dir = scratch("automation-role-headcount");
        let engine = store_at(&dir, 122);
        let role = r#"{"id":1,"automation_id":1,"name":"reviewer","icon":null,"entry_placement_id":null,"agent":null,"model":null,"order_key":"m","created_at":"2026-11-07T00:00:00Z","updated_at":"2026-11-07T00:00:00Z"}"#;
        engine
            .conn()
            .execute_batch(&format!(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name, max_concurrent_runs, order_key, created_at, updated_at)
                 VALUES (1, 1, 'work', 3, 'm', '{at}', '{at}'), (2, 1, 'none', 1, 'n', '{at}', '{at}');
                 INSERT INTO automation_role (id, automation_id, name, order_key, created_at, updated_at)
                 VALUES (1, 1, 'reviewer', 'm', '{at}', '{at}');
                 INSERT INTO automation_version (id, automation_id, version, placements, cfgs, placement_steps, edges, wires, roles, created_at, updated_at)
                 VALUES (1, 1, 1, '[]', '[]', '[]', '[]', '[]', '[{role}]', '{at}', '{at}'),
                        (2, 2, 1, '[]', '[]', '[]', '[]', '[]', '[]', '{at}', '{at}');",
                at = "2026-11-07T00:00:00Z"
            ))
            .unwrap();

        // Stop at v123: v127 gives the automation with no role one, in its version too.
        run(&engine, &dir, steps_through(123), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 123);
        let headcount: i64 =
            engine.conn().query_row("SELECT headcount FROM automation_role WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(headcount, 1);
        let saved = |id: i64| -> serde_json::Value {
            let roles: String = engine
                .conn()
                .query_row("SELECT roles FROM automation_version WHERE id = ?1", [id], |r| r.get(0))
                .unwrap();
            serde_json::from_str(&roles).unwrap()
        };
        assert_eq!(saved(1)[0]["headcount"], serde_json::json!(1), "the role the version holds is one too");
        assert_eq!(saved(1)[0]["name"], serde_json::json!("reviewer"), "the rest of it is kept");
        assert_eq!(saved(2), serde_json::json!([]), "a version with no role is left as it was");
        let gone: i64 = engine
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('automation') WHERE name = 'max_concurrent_runs'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(gone, 0, "the most runs at once is gone");
        // The ops read a role the way the newest version writes it, so the draft is compared there.
        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();
        assert!(
            !crate::ops::automation::unsaved(engine.conn(), 1).unwrap(),
            "the draft still reads as its newest version"
        );
        // The cap is the ops' to check, not the store's: no `CHECK` turns ten away.
        engine
            .conn()
            .execute("INSERT INTO automation_role (automation_id, name, headcount) VALUES (1, 'さくら', 10)", [])
            .unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v127: an automation with no role is given one — named after it, of one, starting where the line
    /// out of its entry's way out for a task taken goes — in the draft and in its newest saved version,
    /// which the draft still reads as. One that has a role keeps its own, and a version of it that holds
    /// none is given a role under an id no row is given later.
    #[test]
    fn every_automation_written_before_v127_has_a_role() {
        let dir = scratch("automation-born-role");
        let engine = store_at(&dir, 126);
        let at = "2026-11-07T00:00:00Z";
        engine
            .conn()
            .execute_batch(&format!(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation_action (id, project_id, name, builtin, builtin_version, order_key)
                 VALUES (1, NULL, 'タスクに着手する', 'take_task', 1, 'm'), (2, 1, '実装', NULL, NULL, 'n');
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name, order_key)
                 VALUES (1, 'action', 1, '着手できるタスクが無い', 'm'), (2, 'action', 1, '着手した', 'n');
                 INSERT INTO automation (id, project_id, name, order_key, created_at, updated_at)
                 VALUES (1, 1, '計画から起票（amenbo）', 'm', '{at}', '{at}'), (2, 1, '開発', 'n', '{at}', '{at}'),
                        (3, 1, '役割あり', 'o', '{at}', '{at}');
                 INSERT INTO automation_placement (id, automation_id, action_id, order_key, created_at, updated_at)
                 VALUES (1, 2, 1, 'm', '{at}', '{at}'), (2, 2, 2, 'n', '{at}', '{at}');
                 UPDATE automation SET entry_placement_id = 1 WHERE id = 2;
                 INSERT INTO automation_edge (id, owner_kind, owner_id, from_id, exit_id, to_id, ends, order_key, created_at, updated_at)
                 VALUES (1, 'automation', 2, 1, 1, NULL, 'done', 'm', '{at}', '{at}'),
                        (2, 'automation', 2, 1, 2, 2, 'go', 'n', '{at}', '{at}');
                 INSERT INTO automation_role (id, automation_id, name, order_key, created_at, updated_at)
                 VALUES (1, 3, 'さくら', 'm', '{at}', '{at}');
                 INSERT INTO automation_version (id, automation_id, version, entry_placement_id, placements, cfgs, placement_steps, edges, wires, roles, created_at, updated_at)
                 VALUES (1, 1, 1, NULL, '[]', '[]', '[]', '[]', '[]', '[]', '{at}', '{at}'),
                        (2, 2, 1, 1, '[]', '[]', '[]', '[{{\"from_id\":1,\"exit_id\":2,\"to_id\":2,\"ends\":\"go\"}}]', '[]', '[]', '{at}', '{at}'),
                        (3, 3, 1, NULL, '[]', '[]', '[]', '[]', '[]', '[]', '{at}', '{at}');"
            ))
            .unwrap();

        // Stop at v131: v132 takes the automation's entry and the copy's mark away.
        run(&engine, &dir, steps_through(131), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 131);
        let roles = |automation: i64| -> Vec<(i64, String, i64, Option<i64>)> {
            let mut stmt = engine
                .conn()
                .prepare(
                    "SELECT id, name, headcount, entry_placement_id FROM automation_role \
                     WHERE automation_id = ?1 ORDER BY id",
                )
                .unwrap();
            stmt.query_map([automation], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };
        let saved = |id: i64| -> serde_json::Value {
            let roles: String = engine
                .conn()
                .query_row("SELECT roles FROM automation_version WHERE id = ?1", [id], |r| r.get(0))
                .unwrap();
            serde_json::from_str(&roles).unwrap()
        };

        let planned = roles(1);
        assert_eq!(planned.len(), 1, "one role");
        assert_eq!((planned[0].1.as_str(), planned[0].2, planned[0].3), ("計画から起票（amenbo）の係", 1, None));
        assert_eq!(saved(1)[0]["id"], serde_json::json!(planned[0].0), "the version holds the same role");
        assert_eq!(saved(1)[0]["name"], serde_json::json!("計画から起票（amenbo）の係"));

        let developing = roles(2);
        assert_eq!(developing.len(), 1);
        assert_eq!(developing[0].3, Some(2), "the round starts where the 着手した line goes");
        assert_eq!(saved(2)[0]["entry_placement_id"], serde_json::json!(2), "and so it does in the version");
        assert_eq!(saved(2)[0]["headcount"], serde_json::json!(1));

        assert_eq!(roles(3), vec![(1, "さくら".to_string(), 1, None)], "a role already there is kept alone");
        let reserved = saved(3)[0]["id"].as_i64().expect("an id");
        assert!(roles(1).iter().chain(&roles(2)).chain(&roles(3)).all(|r| r.0 != reserved), "no row has it");
        engine
            .conn()
            .execute("INSERT INTO automation_role (automation_id, name) VALUES (3, '山田')", [])
            .unwrap();
        let later: i64 = engine.conn().query_row("SELECT MAX(id) FROM automation_role", [], |r| r.get(0)).unwrap();
        assert!(later > reserved, "a role written later is not given it");
        // The ops read a role the way the newest version writes it, so the draft is compared there.
        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();
        assert!(
            !crate::ops::automation::unsaved(engine.conn(), 1).unwrap(),
            "the draft still reads as its newest version"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v127 on a store with no automation writes nothing: no role is made.
    #[test]
    fn a_store_with_no_automation_gets_no_role_at_v127() {
        let dir = scratch("automation-born-role-empty");
        let engine = store_at(&dir, 126);
        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();
        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let n: i64 = engine.conn().query_row("SELECT COUNT(*) FROM automation_role", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v128: a run under way is given the role of the last of its rounds worked under one, or, where it
    /// has taken no task under a role, the first role of its automation that names where its round
    /// starts. A run that has ended is left with none.
    #[test]
    fn every_run_under_way_is_seated_in_a_role_at_v128() {
        let dir = scratch("automation-run-role");
        let engine = store_at(&dir, 127);
        let at = "2026-11-07T00:00:00Z";
        engine
            .conn()
            .execute_batch(&format!(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation_action (id, project_id, name, order_key) VALUES (1, 1, '実装', 'm');
                 INSERT INTO automation (id, project_id, name, order_key, created_at, updated_at)
                 VALUES (1, 1, '開発', 'm', '{at}', '{at}');
                 INSERT INTO automation_placement (id, automation_id, action_id, order_key, created_at, updated_at)
                 VALUES (1, 1, 1, 'm', '{at}', '{at}'), (2, 1, 1, 'n', '{at}', '{at}');
                 INSERT INTO automation_role (id, automation_id, name, entry_placement_id, order_key, created_at, updated_at)
                 VALUES (1, 1, 'さくら', NULL, 'a', '{at}', '{at}'), (2, 1, '山田', 2, 'z', '{at}', '{at}'),
                        (3, 1, '佐藤', 1, 'm', '{at}', '{at}');
                 INSERT INTO automation_run (id, automation_id, project_id, status, created_at, updated_at)
                 VALUES (1, 1, 1, 'running', '{at}', '{at}'), (2, 1, 1, 'paused', '{at}', '{at}'),
                        (3, 1, 1, 'running', '{at}', '{at}'), (4, 1, 1, 'completed', '{at}', '{at}');
                 INSERT INTO automation_run_task (id, run_id, seq, role_id, created_at, updated_at)
                 VALUES (1, 1, 1, 3, '{at}', '{at}'), (2, 1, 2, 2, '{at}', '{at}'), (3, 1, 3, NULL, '{at}', '{at}'),
                        (4, 2, 1, 2, '{at}', '{at}'), (5, 4, 1, 2, '{at}', '{at}');"
            ))
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let seat = |run: i64| -> Option<i64> {
            engine.conn().query_row("SELECT role_id FROM automation_run WHERE id = ?1", [run], |r| r.get(0)).unwrap()
        };
        assert_eq!(seat(1), Some(2), "the role of the last round worked under one");
        assert_eq!(seat(2), Some(2), "a paused run is under way too");
        assert_eq!(seat(3), Some(3), "no round yet: the first role that names where its round starts");
        assert_eq!(seat(4), None, "a run that has ended is left with none");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v128 on a store with no automation only adds the column to an empty table.
    #[test]
    fn a_store_with_no_automation_writes_no_seat_at_v128() {
        let dir = scratch("automation-run-role-empty");
        let engine = store_at(&dir, 127);
        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();
        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let n: i64 = engine.conn().query_row("SELECT COUNT(*) FROM automation_run", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
        let has: i64 = engine
            .conn()
            .query_row("SELECT COUNT(*) FROM pragma_table_info('automation_run') WHERE name = 'role_id'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(has, 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v129: every role already there, and every role a saved version holds, takes its tasks by
    /// priority; a version that holds no role is left as it was; the draft still reads as its newest
    /// version; and no task is touched.
    #[test]
    fn every_role_written_before_v129_takes_by_priority() {
        let dir = scratch("automation-role-take-order");
        let engine = store_at(&dir, 128);
        let role = r#"{"id":1,"automation_id":1,"name":"reviewer","headcount":2,"icon":null,"entry_placement_id":null,"agent":null,"model":null,"order_key":"m","created_at":"2026-11-07T00:00:00Z","updated_at":"2026-11-07T00:00:00Z"}"#;
        engine
            .conn()
            .execute_batch(&format!(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name, order_key, created_at, updated_at)
                 VALUES (1, 1, 'work', 'm', '{at}', '{at}'), (2, 1, 'none', 'n', '{at}', '{at}');
                 INSERT INTO automation_role (id, automation_id, name, headcount, order_key, created_at, updated_at)
                 VALUES (1, 1, 'reviewer', 2, 'm', '{at}', '{at}');
                 INSERT INTO automation_version (id, automation_id, version, placements, cfgs, placement_steps, edges, wires, roles, created_at, updated_at)
                 VALUES (1, 1, 1, '[]', '[]', '[]', '[]', '[]', '[{role}]', '{at}', '{at}'),
                        (2, 2, 1, '[]', '[]', '[]', '[]', '[]', '[]', '{at}', '{at}');",
                at = "2026-11-07T00:00:00Z"
            ))
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let order: String =
            engine.conn().query_row("SELECT take_order FROM automation_role WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(order, "priority");
        let saved = |id: i64| -> serde_json::Value {
            let roles: String = engine
                .conn()
                .query_row("SELECT roles FROM automation_version WHERE id = ?1", [id], |r| r.get(0))
                .unwrap();
            serde_json::from_str(&roles).unwrap()
        };
        assert_eq!(saved(1)[0]["take_order"], serde_json::json!("priority"), "the role the version holds too");
        assert_eq!(saved(1)[0]["headcount"], serde_json::json!(2), "the rest of it is kept");
        assert_eq!(saved(2), serde_json::json!([]), "a version with no role is left as it was");
        assert!(
            !crate::ops::automation::unsaved(engine.conn(), 1).unwrap(),
            "the draft still reads as its newest version"
        );
        // Which words are taken is the ops' to check, not the store's: no `CHECK` turns one away.
        engine
            .conn()
            .execute("INSERT INTO automation_role (automation_id, name, take_order) VALUES (1, 'さくら', 'due')", [])
            .unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v129 on a store with no automation only adds the column to an empty table, and leaves the task
    /// table as it was.
    #[test]
    fn a_store_with_no_automation_only_gains_a_column_at_v129() {
        let dir = scratch("automation-role-take-order-empty");
        let engine = store_at(&dir, 128);
        let columns = |table: &str| -> Vec<String> {
            let mut stmt =
                engine.conn().prepare("SELECT name FROM pragma_table_info(?1) ORDER BY cid").unwrap();
            stmt.query_map([table], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        let task_before = columns("task");
        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();
        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        assert!(columns("automation_role").iter().any(|c| c == "take_order"));
        assert_eq!(columns("task"), task_before, "the task table is not changed");
        let n: i64 = engine.conn().query_row("SELECT COUNT(*) FROM automation_role", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v130: a launch not ended is given the headcount of each role of its automation's newest saved
    /// version, or of its draft where nothing is saved. An ended launch is given none.
    #[test]
    fn every_launch_standing_copies_its_headcount_at_v130() {
        let dir = scratch("automation-launch-role");
        let engine = store_at(&dir, 129);
        let at = "2026-11-08T00:00:00Z";
        let saved = r#"[{"id":1,"automation_id":1,"name":"さくら","headcount":3,"order_key":"a","created_at":"2026-11-08T00:00:00Z","updated_at":"2026-11-08T00:00:00Z"},{"id":2,"automation_id":1,"name":"山田","headcount":2,"order_key":"b","created_at":"2026-11-08T00:00:00Z","updated_at":"2026-11-08T00:00:00Z"}]"#;
        engine
            .conn()
            .execute_batch(&format!(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name, order_key, created_at, updated_at)
                 VALUES (1, 1, '開発', 'm', '{at}', '{at}'), (2, 1, 'レビュー', 'n', '{at}', '{at}');
                 INSERT INTO automation_role (id, automation_id, name, headcount, order_key, created_at, updated_at)
                 VALUES (1, 1, 'さくら', 5, 'a', '{at}', '{at}'), (2, 1, '山田', 2, 'b', '{at}', '{at}'),
                        (3, 2, '佐藤', 4, 'a', '{at}', '{at}');
                 INSERT INTO automation_version (automation_id, version, placements, cfgs, placement_steps, edges, wires, roles, created_at, updated_at)
                 VALUES (1, 1, '[]', '[]', '[]', '[]', '[]', '[]', '{at}', '{at}'),
                        (1, 2, '[]', '[]', '[]', '[]', '[]', '{saved}', '{at}', '{at}');
                 INSERT INTO automation_launch (id, automation_id, project_id, status, created_at, updated_at)
                 VALUES (1, 1, 1, 'running', '{at}', '{at}'), (2, 2, 1, 'paused', '{at}', '{at}'),
                        (3, 1, 1, 'ended', '{at}', '{at}');"
            ))
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let counts = |launch: i64| -> Vec<(i64, i64)> {
            let mut stmt = engine
                .conn()
                .prepare("SELECT role_id, headcount FROM automation_launch_role WHERE launch_id = ?1 ORDER BY role_id")
                .unwrap();
            stmt.query_map([launch], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect()
        };
        assert_eq!(counts(1), vec![(1, 3), (2, 2)], "the newest saved version, not the draft");
        assert_eq!(counts(2), vec![(3, 4)], "a paused launch too, from the draft where nothing is saved");
        assert_eq!(counts(3), vec![], "an ended launch is given none");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v130 on a store with no automation only creates an empty table.
    #[test]
    fn a_store_with_no_automation_writes_no_launch_headcount_at_v130() {
        let dir = scratch("automation-launch-role-empty");
        let engine = store_at(&dir, 129);
        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();
        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let n: i64 =
            engine.conn().query_row("SELECT COUNT(*) FROM automation_launch_role", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v136: an automation written before the step arrives with no classification for its failed round's
    /// task — which value that is was nobody's to say — and one value per axis can be written after.
    #[test]
    fn an_automation_written_before_v136_names_no_failure_classification() {
        let dir = scratch("automation-failure-value");
        let engine = store_at(&dir, 135);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO dimension (id, project_id, name) VALUES (1, 1, 'テーマ');
                 INSERT INTO dimension_value (id, dimension_id, name) VALUES (1, 1, '画面'), (2, 1, '記録');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let rows: i64 =
            engine.conn().query_row("SELECT COUNT(*) FROM automation_failure_value", [], |r| r.get(0)).unwrap();
        assert_eq!(rows, 0, "nothing is guessed");
        engine
            .conn()
            .execute(
                "INSERT INTO automation_failure_value (automation_id, dimension_id, value_id) VALUES (1, 1, 1)",
                [],
            )
            .unwrap();
        let second = engine.conn().execute(
            "INSERT INTO automation_failure_value (automation_id, dimension_id, value_id) VALUES (1, 1, 2)",
            [],
        );
        assert!(second.is_err(), "one value per axis");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v133: a round written before the step names no seat — the order runs left their seats in was not
    /// kept — and a seat can be written on it after.
    #[test]
    fn a_round_written_before_v133_names_no_seat() {
        let dir = scratch("automation-run-task-seat");
        let engine = store_at(&dir, 132);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO task (id, title, status, project_id) VALUES (1, 'work', 'todo', 1), (2, 'incident', 'todo', 1);
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'failed');
                 INSERT INTO automation_run_task (id, run_id, seq, task_id, incident_task_id) VALUES (1, 1, 1, 1, 2);",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let seat: Option<i64> =
            engine.conn().query_row("SELECT seat FROM automation_run_task WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(seat, None, "no seat was kept before");
        engine.conn().execute("UPDATE automation_run_task SET seat = 2 WHERE id = 1", []).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v137: every role written before the step starts by a task, and so does every role a saved version
    /// holds, so the draft still reads as its newest version.
    #[test]
    fn every_role_written_before_v137_starts_by_a_task() {
        let dir = scratch("automation-role-starts-by");
        let engine = store_at(&dir, 136);
        let role = r#"{"id":1,"automation_id":1,"name":"reviewer","headcount":2,"take_order":"due","icon":null,"entry_placement_id":null,"agent":null,"model":null,"order_key":"m","created_at":"2026-11-10T00:00:00Z","updated_at":"2026-11-10T00:00:00Z"}"#;
        engine
            .conn()
            .execute_batch(&format!(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name, order_key, created_at, updated_at)
                 VALUES (1, 1, 'work', 'm', '{at}', '{at}'), (2, 1, 'none', 'n', '{at}', '{at}');
                 INSERT INTO automation_role (id, automation_id, name, headcount, take_order, order_key, created_at, updated_at)
                 VALUES (1, 1, 'reviewer', 2, 'due', 'm', '{at}', '{at}');
                 INSERT INTO automation_version (id, automation_id, version, placements, cfgs, placement_steps, edges, wires, roles, created_at, updated_at)
                 VALUES (1, 1, 1, '[]', '[]', '[]', '[]', '[]', '[{role}]', '{at}', '{at}'),
                        (2, 2, 1, '[]', '[]', '[]', '[]', '[]', '[]', '{at}', '{at}');",
                at = "2026-11-10T00:00:00Z"
            ))
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let start: String =
            engine.conn().query_row("SELECT starts_by FROM automation_role WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(start, "task");
        let saved = |id: i64| -> serde_json::Value {
            let roles: String = engine
                .conn()
                .query_row("SELECT roles FROM automation_version WHERE id = ?1", [id], |r| r.get(0))
                .unwrap();
            serde_json::from_str(&roles).unwrap()
        };
        assert_eq!(saved(1)[0]["starts_by"], serde_json::json!("task"), "the role the version holds too");
        assert_eq!(saved(1)[0]["take_order"], serde_json::json!("due"), "the rest of it is kept");
        assert_eq!(saved(2), serde_json::json!([]), "a version with no role is left as it was");
        assert!(
            !crate::ops::automation::unsaved(engine.conn(), 1).unwrap(),
            "the draft still reads as its newest version"
        );
        // Which words are taken is the ops' to check, not the store's: no `CHECK` turns one away.
        engine
            .conn()
            .execute("INSERT INTO automation_role (automation_id, name, starts_by) VALUES (1, 'さくら', 'trigger')", [])
            .unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v131: every role a launch already holds arrives taking tasks — no build before this one could stop
    /// a role on its own — and the task table is not changed.
    #[test]
    fn every_launch_role_already_written_is_not_held_at_v131() {
        let dir = scratch("automation-launch-role-held");
        let engine = store_at(&dir, 130);
        let at = "2026-11-08T00:00:00Z";
        engine
            .conn()
            .execute_batch(&format!(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name, order_key, created_at, updated_at)
                 VALUES (1, 1, '開発', 'm', '{at}', '{at}');
                 INSERT INTO automation_launch (id, automation_id, project_id, status, created_at, updated_at)
                 VALUES (1, 1, 1, 'running', '{at}', '{at}');
                 INSERT INTO automation_launch_role (launch_id, role_id, headcount, created_at, updated_at)
                 VALUES (1, 1, 3, '{at}', '{at}'), (1, 2, 1, '{at}', '{at}');"
            ))
            .unwrap();
        let columns = |table: &str| -> Vec<String> {
            let mut stmt =
                engine.conn().prepare("SELECT name FROM pragma_table_info(?1) ORDER BY cid").unwrap();
            stmt.query_map([table], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        let task_before = columns("task");

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let mut stmt = engine
            .conn()
            .prepare("SELECT headcount, held FROM automation_launch_role ORDER BY role_id")
            .unwrap();
        let rows: Vec<(i64, bool)> =
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|v| v.unwrap()).collect();
        assert_eq!(rows, vec![(3, false), (1, false)], "the headcount is kept, and nothing is held");
        assert!(
            engine.conn().execute("UPDATE automation_launch_role SET held = 2 WHERE role_id = 1", []).is_err(),
            "only the two booleans go in"
        );
        assert_eq!(columns("task"), task_before, "the task table is not changed");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v132 on a store with no automation drops the three columns of empty tables, writes no row, and
    /// leaves the task table as it was.
    #[test]
    fn a_store_with_no_automation_only_loses_the_entry_columns_at_v132() {
        let dir = scratch("automation-entry-gone-empty");
        let engine = store_at(&dir, 131);
        let columns = |table: &str| -> Vec<String> {
            let mut stmt =
                engine.conn().prepare("SELECT name FROM pragma_table_info(?1) ORDER BY cid").unwrap();
            stmt.query_map([table], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        let task_before = columns("task");

        run(&engine, &dir, steps_through(165), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 165);
        assert!(!columns("automation").iter().any(|c| c == "entry_placement_id"));
        assert!(!columns("automation_version").iter().any(|c| c == "entry_placement_id"));
        assert!(!columns("automation_run_def").iter().any(|c| c == "entry"));
        assert!(columns("automation_role").iter().any(|c| c == "entry_placement_id"), "a role's start stays");
        assert_eq!(columns("task"), task_before, "the task table is not changed");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v132: the entry of an automation none of whose roles names a start is carried onto its first role
    /// where it takes a task — in the draft and in the newest saved version — and let go anywhere else.
    /// The columns go, and what referenced the automation still does.
    #[test]
    fn the_entry_that_takes_a_task_is_carried_onto_the_first_role_at_v132() {
        let dir = scratch("automation-entry-gone");
        let engine = store_at(&dir, 131);
        let at = "2026-11-08T00:00:00Z";
        let role = |id: i64, automation: i64, start: &str| {
            format!(
                r#"{{"id":{id},"automation_id":{automation},"name":"さくら","headcount":1,"take_order":"priority","icon":null,"entry_placement_id":{start},"agent":null,"model":null,"order_key":"a","created_at":"{at}","updated_at":"{at}"}}"#
            )
        };
        let placements = |take: i64, other: i64| {
            format!(r#"[{{"id":{take},"automation_id":1,"action_id":1}},{{"id":{other},"automation_id":1,"action_id":2}}]"#)
        };
        let saved_nowhere = format!("[{},{}]", role(1, 1, "null"), role(2, 1, "null"));
        let saved_elsewhere = format!("[{}]", role(3, 2, "4"));
        let saved_on_work = format!("[{}]", role(4, 3, "null"));
        engine
            .conn()
            .execute_batch(&format!(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation_action (id, name, builtin, order_key, created_at, updated_at)
                 VALUES (1, '着手する', 'take_task', 'a', '{at}', '{at}'), (2, '直す', NULL, 'b', '{at}', '{at}');
                 INSERT INTO automation (id, project_id, name, order_key, created_at, updated_at)
                 VALUES (1, 1, '開発', 'a', '{at}', '{at}'), (2, 1, 'レビュー', 'b', '{at}', '{at}'),
                        (3, 1, '下書き', 'c', '{at}', '{at}');
                 INSERT INTO automation_placement (id, automation_id, action_id, order_key, created_at, updated_at)
                 VALUES (1, 1, 1, 'a', '{at}', '{at}'), (2, 1, 2, 'b', '{at}', '{at}'),
                        (3, 2, 1, 'a', '{at}', '{at}'), (4, 2, 1, 'b', '{at}', '{at}'),
                        (5, 3, 2, 'a', '{at}', '{at}');
                 UPDATE automation SET entry_placement_id = 1 WHERE id = 1;
                 UPDATE automation SET entry_placement_id = 3 WHERE id = 2;
                 UPDATE automation SET entry_placement_id = 5 WHERE id = 3;
                 INSERT INTO automation_role (id, automation_id, name, entry_placement_id, order_key, created_at, updated_at)
                 VALUES (1, 1, 'さくら', NULL, 'a', '{at}', '{at}'), (2, 1, '山田', NULL, 'b', '{at}', '{at}'),
                        (3, 2, '佐藤', 4, 'a', '{at}', '{at}'), (4, 3, 'Alice', NULL, 'a', '{at}', '{at}');
                 INSERT INTO automation_version (automation_id, version, entry_placement_id, placements, cfgs, placement_steps, edges, wires, roles, created_at, updated_at)
                 VALUES (1, 1, 1, '{p1}', '[]', '[]', '[]', '[]', '[]', '{at}', '{at}'),
                        (1, 2, 1, '{p1}', '[]', '[]', '[]', '[]', '{saved_nowhere}', '{at}', '{at}'),
                        (2, 1, 3, '{p2}', '[]', '[]', '[]', '[]', '{saved_elsewhere}', '{at}', '{at}'),
                        (3, 1, 5, '{p3}', '[]', '[]', '[]', '[]', '{saved_on_work}', '{at}', '{at}');
                 INSERT INTO automation_run (id, automation_id, project_id, status, created_at, updated_at)
                 VALUES (1, 1, 1, 'running', '{at}', '{at}');
                 INSERT INTO automation_run_def (id, run_id, placement_id, name, agent, exits, ins, cfg, entry, roles, created_at, updated_at)
                 VALUES (1, 1, 1, '着手する', '', '[]', '[]', '[]', 1, '[1]', '{at}', '{at}');",
                p1 = placements(1, 2),
                p2 = placements(3, 4),
                p3 = placements(6, 5),
            ))
            .unwrap();

        run(&engine, &dir, steps_through(165), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 165);
        let conn = engine.conn();
        let starts: Vec<(i64, Option<i64>, String)> = {
            let mut stmt =
                conn.prepare("SELECT id, entry_placement_id, updated_at FROM automation_role ORDER BY id").unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|r| r.unwrap()).collect()
        };
        assert_eq!(
            starts,
            vec![
                (1, Some(1), at.to_string()),
                (2, None, at.to_string()),
                (3, Some(4), at.to_string()),
                (4, None, at.to_string()),
            ],
            "the first role of the first takes its entry; a role that names a start keeps it, and an entry \
             that takes no task is let go",
        );
        let saved = |automation: i64, version: i64| -> Vec<serde_json::Value> {
            let roles: String = conn
                .query_row(
                    "SELECT roles FROM automation_version WHERE automation_id = ?1 AND version = ?2",
                    [automation, version],
                    |r| r.get(0),
                )
                .unwrap();
            serde_json::from_str(&roles).unwrap()
        };
        assert_eq!(saved(1, 2)[0]["entry_placement_id"], serde_json::json!(1), "and so does the newest version");
        assert_eq!(saved(1, 2)[1]["entry_placement_id"], serde_json::Value::Null);
        assert!(saved(1, 1).is_empty(), "an older version is not touched");
        assert_eq!(saved(2, 1)[0]["entry_placement_id"], serde_json::json!(4));
        assert_eq!(saved(3, 1)[0]["entry_placement_id"], serde_json::Value::Null);

        let has = |table: &str, column: &str| -> bool {
            conn.query_row(
                "SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name = ?2",
                [table, column],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
                > 0
        };
        assert!(!has("automation", "entry_placement_id"));
        assert!(!has("automation_version", "entry_placement_id"));
        assert!(!has("automation_run_def", "entry"));
        let roles: String = conn.query_row("SELECT roles FROM automation_run_def WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(roles, "[1]", "the copy keeps the roles that start at it");
        let broken: i64 = conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
        assert_eq!(broken, 0, "what referenced the automation still does");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v134: a role v133 left starting where the built-in's line for a task taken goes is started on
    /// the built-in again — in the draft and in the newest saved version, with no `updated_at` moved. A
    /// role on the built-in already, one where no such line goes, and one where only the line for no
    /// task to take goes are left as they are, and so is an older version.
    #[test]
    fn a_role_started_past_the_built_in_that_takes_a_task_is_taken_back_at_v134() {
        let dir = scratch("automation-role-start-back");
        let engine = store_at(&dir, 133);
        let at = "2026-11-09T00:00:00Z";
        let role = |id: i64, automation: i64, start: i64| {
            format!(
                r#"{{"id":{id},"automation_id":{automation},"name":"さくら","headcount":1,"take_order":"priority","icon":null,"entry_placement_id":{start},"agent":null,"model":null,"order_key":"m","created_at":"{at}","updated_at":"{at}"}}"#
            )
        };
        let placements = |automation: i64, ids: &[(i64, i64)]| {
            let each: Vec<String> = ids
                .iter()
                .map(|(id, action)| format!(r#"{{"id":{id},"automation_id":{automation},"action_id":{action}}}"#))
                .collect();
            format!("[{}]", each.join(","))
        };
        let edge = |from: i64, exit: i64, to: i64| {
            format!(r#"[{{"from_id":{from},"exit_id":{exit},"to_id":{to},"ends":"go"}}]"#)
        };
        engine
            .conn()
            .execute_batch(&format!(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO task (id, title, status, project_id, created_at, updated_at)
                 VALUES (1, 'work', 'todo', 1, '{at}', '{at}');
                 INSERT INTO automation_action (id, project_id, name, builtin, builtin_version, order_key)
                 VALUES (1, NULL, 'タスクに着手する', 'take_task', 1, 'm'), (2, 1, '実装', NULL, NULL, 'n'),
                        (3, 1, 'レビュー', NULL, NULL, 'o');
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name, order_key)
                 VALUES (1, 'action', 1, '着手できるタスクが無い', 'm'), (2, 'action', 1, '着手した', 'n');
                 INSERT INTO automation (id, project_id, name, order_key, created_at, updated_at)
                 VALUES (1, 1, '開発', 'm', '{at}', '{at}'), (2, 1, '着手済み', 'n', '{at}', '{at}'),
                        (3, 1, '線なし', 'o', '{at}', '{at}'), (4, 1, '空振り', 'p', '{at}', '{at}');
                 INSERT INTO automation_placement (id, automation_id, action_id, order_key, created_at, updated_at)
                 VALUES (1, 1, 1, 'm', '{at}', '{at}'), (2, 1, 2, 'n', '{at}', '{at}'),
                        (3, 2, 1, 'm', '{at}', '{at}'), (4, 2, 2, 'n', '{at}', '{at}'),
                        (5, 3, 1, 'm', '{at}', '{at}'), (6, 3, 2, 'n', '{at}', '{at}'), (7, 3, 3, 'o', '{at}', '{at}'),
                        (8, 4, 1, 'm', '{at}', '{at}'), (9, 4, 2, 'n', '{at}', '{at}');
                 INSERT INTO automation_edge (id, owner_kind, owner_id, from_id, exit_id, to_id, ends, order_key, created_at, updated_at)
                 VALUES (1, 'automation', 1, 1, 2, 2, 'go', 'm', '{at}', '{at}'),
                        (2, 'automation', 2, 3, 2, 4, 'go', 'm', '{at}', '{at}'),
                        (3, 'automation', 3, 5, 2, 6, 'go', 'm', '{at}', '{at}'),
                        (4, 'automation', 4, 8, 1, 9, 'go', 'm', '{at}', '{at}');
                 INSERT INTO automation_role (id, automation_id, name, entry_placement_id, order_key, created_at, updated_at)
                 VALUES (1, 1, 'さくら', 2, 'm', '{at}', '{at}'), (2, 2, '山田', 3, 'm', '{at}', '{at}'),
                        (3, 3, '佐藤', 7, 'm', '{at}', '{at}'), (4, 4, 'Alice', 9, 'm', '{at}', '{at}');
                 INSERT INTO automation_version (id, automation_id, version, placements, cfgs, placement_steps, edges, wires, roles, created_at, updated_at)
                 VALUES (1, 1, 1, '{p1}', '[]', '[]', '{e1}', '[]', '[{r1}]', '{at}', '{at}'),
                        (2, 1, 2, '{p1}', '[]', '[]', '{e1}', '[]', '[{r1}]', '{at}', '{at}'),
                        (3, 2, 1, '{p2}', '[]', '[]', '{e2}', '[]', '[{r2}]', '{at}', '{at}'),
                        (4, 3, 1, '{p3}', '[]', '[]', '{e3}', '[]', '[{r3}]', '{at}', '{at}'),
                        (5, 4, 1, '{p4}', '[]', '[]', '{e4}', '[]', '[{r4}]', '{at}', '{at}');",
                p1 = placements(1, &[(1, 1), (2, 2)]),
                p2 = placements(2, &[(3, 1), (4, 2)]),
                p3 = placements(3, &[(5, 1), (6, 2), (7, 3)]),
                p4 = placements(4, &[(8, 1), (9, 2)]),
                e1 = edge(1, 2, 2),
                e2 = edge(3, 2, 4),
                e3 = edge(5, 2, 6),
                e4 = edge(8, 1, 9),
                r1 = role(1, 1, 2),
                r2 = role(2, 2, 3),
                r3 = role(3, 3, 7),
                r4 = role(4, 4, 9),
            ))
            .unwrap();
        let task_before: (String, String) = engine
            .conn()
            .query_row("SELECT status, updated_at FROM task WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let conn = engine.conn();
        let starts: Vec<(i64, Option<i64>, String)> = {
            let mut stmt =
                conn.prepare("SELECT id, entry_placement_id, updated_at FROM automation_role ORDER BY id").unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|r| r.unwrap()).collect()
        };
        assert_eq!(
            starts,
            vec![
                (1, Some(1), at.to_string()),
                (2, Some(3), at.to_string()),
                (3, Some(7), at.to_string()),
                (4, Some(9), at.to_string()),
            ],
            "the role started past the built-in is started on it; one on it already, one no line for a task \
             taken goes to, and one only the line for no task to take goes to keep their start",
        );
        let saved = |id: i64| -> (serde_json::Value, String) {
            let (roles, updated_at): (String, String) = conn
                .query_row("SELECT roles, updated_at FROM automation_version WHERE id = ?1", [id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .unwrap();
            let roles: Vec<serde_json::Value> = serde_json::from_str(&roles).unwrap();
            (roles[0]["entry_placement_id"].clone(), updated_at)
        };
        assert_eq!(saved(2), (serde_json::json!(1), at.to_string()), "and so is the newest version's");
        assert_eq!(saved(1), (serde_json::json!(2), at.to_string()), "an older version is not touched");
        assert_eq!(saved(3).0, serde_json::json!(3));
        assert_eq!(saved(4).0, serde_json::json!(7));
        assert_eq!(saved(5).0, serde_json::json!(9));
        let automations_moved: i64 = conn
            .query_row("SELECT COUNT(*) FROM automation WHERE updated_at <> ?1", [at], |r| r.get(0))
            .unwrap();
        assert_eq!(automations_moved, 0, "no automation's updated_at is moved");
        let task_after: (String, String) = conn
            .query_row("SELECT status, updated_at FROM task WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!(task_after, task_before, "no task is touched");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v138: the built-in that takes a task loses the setting that chose whether it waits and the way
    /// out for nothing to take — off the library's action and its step, and off every automation's
    /// draft and saved versions: the lines from that way out and the answers to that setting go, and
    /// everything else stays. A person's action that names the same setting and way out keeps its own.
    /// The action keeps its version, and no `updated_at` or task is moved.
    #[test]
    fn the_way_out_for_nothing_to_take_and_its_setting_are_gone_at_v138() {
        let dir = scratch("take-task-none-gone");
        let engine = store_at(&dir, 137);
        let at = "2026-11-09T00:00:00Z";
        let filter = r#"{\"assignee\":[\"ai\"]}"#;
        let cfgs = |placement: i64| {
            format!(
                r#"[{{"id":{a},"owner_kind":"placement","owner_id":{placement},"name":"絞り込み","value":"{filter}"}},{{"id":{b},"owner_kind":"placement","owner_id":{placement},"name":"着手できるタスクが無いとき","value":"\"着手できるタスクが出るまで待つ\""}}]"#,
                a = placement * 10 + 1,
                b = placement * 10 + 2,
            )
        };
        let edges = |from: i64, none: i64, taken: i64, to: i64| {
            format!(
                r#"[{{"id":{a},"from_id":{from},"exit_id":{taken},"to_id":{to},"ends":"go"}},{{"id":{b},"from_id":{from},"exit_id":{none},"to_id":null,"ends":"done"}}]"#,
                a = from * 10 + 1,
                b = from * 10 + 2,
            )
        };
        engine
            .conn()
            .execute_batch(&format!(
                r#"INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO task (id, title, status, project_id, created_at, updated_at)
                 VALUES (1, 'work', 'todo', 1, '{at}', '{at}');
                 INSERT INTO automation_action (id, project_id, name, builtin, builtin_version, order_key)
                 VALUES (1, NULL, 'タスクに着手する', 'take_task', 1, 'm'), (2, 1, 'mine', NULL, NULL, 'n');
                 INSERT INTO automation_action_step (id, action_id, name) VALUES (1, 1, 'タスクに着手する'), (2, 2, 'mine');
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name, order_key)
                 VALUES (1, 'action', 1, '着手した', 'm'), (2, 'action', 1, '着手できるタスクが無い', 'n'),
                        (3, 'step', 1, '着手した', 'm'), (4, 'step', 1, '着手できるタスクが無い', 'n'),
                        (5, 'action', 2, '着手できるタスクが無い', 'm'), (6, 'step', 2, '着手できるタスクが無い', 'm');
                 INSERT INTO automation_port (id, owner_kind, owner_id, direction, name, kind)
                 VALUES (1, 'exit', 1, 'out', 'タスク', 'task_take'), (2, 'exit', 3, 'out', 'タスク', 'task_take');
                 INSERT INTO automation_cfg (id, owner_kind, owner_id, name, kind, options, value)
                 VALUES (1, 'action', 1, '絞り込み', 'taskfilter', NULL, NULL),
                        (2, 'action', 1, '着手できるタスクが無いとき', 'choice', '["a","b"]', NULL),
                        (3, 'placement', 1, '絞り込み', 'taskfilter', NULL, '{filter}'),
                        (4, 'placement', 1, '着手できるタスクが無いとき', 'choice', NULL, '"着手できるタスクが出るまで待つ"'),
                        (5, 'action', 2, '着手できるタスクが無いとき', 'choice', '["a"]', NULL),
                        (6, 'placement', 2, '着手できるタスクが無いとき', 'choice', NULL, '"a"');
                 INSERT INTO automation (id, project_id, name, order_key, created_at, updated_at)
                 VALUES (1, 1, '開発', 'm', '{at}', '{at}');
                 INSERT INTO automation_placement (id, automation_id, action_id, order_key, created_at, updated_at)
                 VALUES (1, 1, 1, 'm', '{at}', '{at}'), (2, 1, 2, 'n', '{at}', '{at}');
                 INSERT INTO automation_edge (id, owner_kind, owner_id, from_id, exit_id, to_id, ends, exit_to_id, order_key, created_at, updated_at)
                 VALUES (1, 'action', 1, 1, 3, NULL, 'exit', 1, 'm', '{at}', '{at}'),
                        (2, 'action', 1, 1, 4, NULL, 'exit', 2, 'n', '{at}', '{at}'),
                        (3, 'automation', 1, 1, 1, 2, 'go', NULL, 'm', '{at}', '{at}'),
                        (4, 'automation', 1, 1, 2, NULL, 'done', NULL, 'n', '{at}', '{at}'),
                        (5, 'automation', 1, 2, 5, NULL, 'done', NULL, 'o', '{at}', '{at}');
                 INSERT INTO automation_wire (id, owner_kind, owner_id, from_id, from_exit_id, from_port_id, to_id, to_port_id)
                 VALUES (1, 'action', 1, 1, 3, 2, 0, 1);
                 INSERT INTO automation_role (id, automation_id, name, entry_placement_id, order_key, created_at, updated_at)
                 VALUES (1, 1, 'さくら', 1, 'm', '{at}', '{at}');
                 INSERT INTO automation_version (id, automation_id, version, placements, cfgs, placement_steps, edges, wires, roles, created_at, updated_at)
                 VALUES (1, 1, 1, '{placed}', '{c1}', '[]', '{e1}', '[]', '[]', '{at}', '{at}'),
                        (2, 1, 2, '{placed}', '{c1}', '[]', '{e1}', '[]', '[]', '{at}', '{at}');"#,
                placed = r#"[{"id":1,"automation_id":1,"action_id":1},{"id":2,"automation_id":1,"action_id":2}]"#,
                c1 = cfgs(1),
                e1 = edges(1, 2, 1, 2),
            ))
            .unwrap();
        let task_before: (String, String) = engine
            .conn()
            .query_row("SELECT status, updated_at FROM task WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let conn = engine.conn();
        let ids = |sql: &str| -> Vec<i64> {
            let mut stmt = conn.prepare(sql).unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        assert_eq!(ids("SELECT id FROM automation_exit ORDER BY id"), vec![1, 3, 5, 6], "the built-in's way out is gone");
        assert_eq!(ids("SELECT id FROM automation_port ORDER BY id"), vec![1, 2], "what 着手した hands on stays");
        assert_eq!(ids("SELECT id FROM automation_cfg ORDER BY id"), vec![1, 3, 5, 6], "the setting and its answer are gone");
        assert_eq!(ids("SELECT id FROM automation_edge ORDER BY id"), vec![1, 3, 5], "the lines from that way out are gone");
        assert_eq!(ids("SELECT id FROM automation_wire ORDER BY id"), vec![1]);
        assert_eq!(
            ids("SELECT builtin_version FROM automation_action WHERE id = 1"),
            vec![1],
            "the action keeps the version its placements stand on",
        );
        for version in [1, 2] {
            let (cfgs, edges, updated_at): (String, String, String) = conn
                .query_row("SELECT cfgs, edges, updated_at FROM automation_version WHERE id = ?1", [version], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .unwrap();
            let names: Vec<serde_json::Value> = serde_json::from_str::<Vec<serde_json::Value>>(&cfgs)
                .unwrap()
                .into_iter()
                .map(|c| c["name"].clone())
                .collect();
            assert_eq!(names, vec![serde_json::json!("絞り込み")], "version {version}: the filter's answer stays");
            let exits: Vec<serde_json::Value> = serde_json::from_str::<Vec<serde_json::Value>>(&edges)
                .unwrap()
                .into_iter()
                .map(|e| e["exit_id"].clone())
                .collect();
            assert_eq!(exits, vec![serde_json::json!(1)], "version {version}: the line from 着手した stays");
            assert_eq!(updated_at, at);
        }
        let automations_moved: i64 = conn
            .query_row("SELECT COUNT(*) FROM automation WHERE updated_at <> ?1", [at], |r| r.get(0))
            .unwrap();
        assert_eq!(automations_moved, 0, "no automation's updated_at is moved");
        let task_after: (String, String) = conn
            .query_row("SELECT status, updated_at FROM task WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!(task_after, task_before, "no task is touched");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v139: a trigger and a run written at v138 are kept as they were, the trigger handing on no data
    /// and no file, and the run handed nothing by a trigger.
    #[test]
    fn a_trigger_and_a_run_are_kept_as_they_were_at_v139() {
        let dir = scratch("trigger-hands-on");
        let engine = store_at(&dir, 138);
        let at = "2026-11-10T00:00:00Z";
        engine
            .conn()
            .execute_batch(&format!(
                r#"INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name, created_at, updated_at) VALUES (1, 1, 'auto', '{at}', '{at}');
                 INSERT INTO automation_trigger (id, automation_id, enabled, name, when_kind, every_minutes, task_kind,
                                                 task_title, task_notes, next_at, order_key, created_at, updated_at)
                 VALUES (1, 1, 1, '毎朝', 'every', 60, 'fixed', '在庫を見る', 'メモ', '{at}', 'm', '{at}', '{at}');
                 INSERT INTO automation_run (id, automation_id, project_id, status, started_at, created_at, updated_at)
                 VALUES (1, 1, 1, 'running', '{at}', '{at}', '{at}');"#
            ))
            .unwrap();

        run(&engine, &dir, steps_through(139), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 139);
        // Both are read by their columns rather than through the registry, which names the
        // columns of v140 and later steps too.
        type Handing = (String, Option<String>, Option<String>, Option<String>, Option<String>);
        let trigger: Handing = engine
            .conn()
            .query_row(
                "SELECT task_kind, task_title, task_notes, task_data, task_files FROM automation_trigger WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(
            trigger,
            ("fixed".into(), Some("在庫を見る".into()), Some("メモ".into()), None, None),
            "hands on no data and no file",
        );
        type Started = (Option<String>, Option<String>, Option<String>, Option<String>);
        let run: Started = engine
            .conn()
            .query_row(
                "SELECT start_trigger, start_title, start_notes, start_data FROM automation_run WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            run,
            (None, None, None, None),
            "handed nothing by a trigger",
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v140: a run written before the step names no trigger and no failure, and the two columns point
    /// at a trigger and a task.
    #[test]
    fn a_run_written_before_v140_names_no_trigger_and_no_incident() {
        let dir = scratch("run-trigger-incident");
        let engine = store_at(&dir, 139);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO task (id, title, status, project_id) VALUES (1, 'incident', 'todo', 1);
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_trigger (id, automation_id, name) VALUES (1, 1, 'every');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'failed');",
            )
            .unwrap();

        run(&engine, &dir, steps_through(140), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 140);
        let (trigger, incident): (Option<i64>, Option<i64>) = engine
            .conn()
            .query_row("SELECT trigger_id, incident_task_id FROM automation_run WHERE id = 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((trigger, incident), (None, None), "no run was told by its trigger before");
        engine
            .conn()
            .execute("UPDATE automation_run SET trigger_id = 1, incident_task_id = 1 WHERE id = 1", [])
            .unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v141: a trigger written at v140 keeps its kind, and a trigger may then hand on what its own
    /// script writes.
    #[test]
    fn a_trigger_may_hand_on_what_its_script_writes_at_v141() {
        let dir = scratch("trigger-asked");
        let engine = store_at(&dir, 140);
        let at = "2026-11-10T00:00:00Z";
        engine
            .conn()
            .execute_batch(&format!(
                r#"INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name, created_at, updated_at) VALUES (1, 1, 'auto', '{at}', '{at}');
                 INSERT INTO automation_trigger (id, automation_id, enabled, name, when_kind, every_minutes, task_kind,
                                                 task_title, task_notes, next_at, order_key, created_at, updated_at)
                 VALUES (1, 1, 1, '毎朝', 'every', 60, 'fixed', '在庫を見る', 'メモ', '{at}', 'm', '{at}', '{at}');"#
            ))
            .unwrap();
        let asked = format!(
            r#"INSERT INTO automation_trigger (id, automation_id, enabled, name, when_kind, script_program, script_args,
                                               script_timeout_minutes, task_kind, next_at, order_key, created_at, updated_at)
             VALUES (2, 1, 1, 'issue の監視', 'script', '/usr/local/bin/watch', '[]', 30, 'asked', '{at}', 'n', '{at}', '{at}');"#
        );
        assert!(engine.conn().execute_batch(&asked).is_err(), "v140 does not admit asked");

        run(&engine, &dir, steps_through(141), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 141);
        engine.conn().execute_batch(&asked).unwrap();
        // Read by its columns rather than through the registry, which names later steps' columns too.
        let read = |id: i64| -> (String, Option<String>) {
            engine
                .conn()
                .query_row("SELECT task_kind, task_title FROM automation_trigger WHERE id = ?1", [id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .unwrap()
        };
        assert_eq!(read(1), ("fixed".into(), Some("在庫を見る".into())));
        assert_eq!(read(2), ("asked".into(), None));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v141: a store with no automation is raised past it with nothing written.
    #[test]
    fn a_store_with_no_automation_is_raised_past_v141_with_nothing_written() {
        let dir = scratch("trigger-asked-empty");
        let engine = store_at(&dir, 140);

        run(&engine, &dir, steps_through(141), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 141);
        let count: i64 =
            engine.conn().query_row("SELECT COUNT(*) FROM automation_trigger", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v142: a trigger and a run written at v141 are kept as they were, the trigger handing on no key
    /// and the run started with none — read back through the registry — and both may then carry one.
    #[test]
    fn a_trigger_and_a_run_carry_no_key_until_given_one_at_v142() {
        let dir = scratch("trigger-key");
        let engine = store_at(&dir, 141);
        let at = "2026-11-10T00:00:00Z";
        engine
            .conn()
            .execute_batch(&format!(
                r#"INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name, created_at, updated_at) VALUES (1, 1, 'auto', '{at}', '{at}');
                 INSERT INTO automation_trigger (id, automation_id, enabled, name, when_kind, every_minutes, task_kind,
                                                 task_title, task_notes, task_data, next_at, order_key, created_at, updated_at)
                 VALUES (1, 1, 1, '毎朝', 'every', 60, 'fixed', '在庫を見る', 'メモ', '{{"a":1}}', '{at}', 'm', '{at}', '{at}');
                 INSERT INTO automation_run (id, automation_id, project_id, status, started_at, start_trigger, start_title,
                                             trigger_id, created_at, updated_at)
                 VALUES (1, 1, 1, 'running', '{at}', '毎朝', '在庫を見る', 1, '{at}', '{at}');"#
            ))
            .unwrap();

        run(&engine, &dir, steps_through(142), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 142);
        // Read through the registry once the store is raised to the latest, as the registry names the
        // later steps' columns too.
        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();
        let trigger = crate::store_engine::read::automation_trigger(engine.conn(), 1).unwrap().expect("the trigger");
        assert_eq!(
            trigger.task,
            crate::model::TriggerTask::Fixed {
                title: "在庫を見る".into(),
                notes: "メモ".into(),
                data: Some(r#"{"a":1}"#.into()),
                files: Vec::new(),
                key: None,
            },
        );
        let run = crate::store_engine::read::automation_run(engine.conn(), 1).unwrap().expect("the run");
        assert_eq!(
            (run.start_trigger.as_deref(), run.start_title.as_deref(), run.trigger_id, run.start_key),
            (Some("毎朝"), Some("在庫を見る"), Some(1), None),
        );
        engine
            .conn()
            .execute_batch(
                "UPDATE automation_trigger SET task_key = 'issue-123' WHERE id = 1;
                 UPDATE automation_run SET start_key = 'issue-123' WHERE id = 1;",
            )
            .unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v143: a trigger written at v142 files its task with no priority and no classification, and a
    /// trigger may then be given both — read back through the registry.
    #[test]
    fn a_trigger_files_its_task_unclassified_after_v143() {
        let dir = scratch("trigger-classify");
        let engine = store_at(&dir, 142);
        let at = "2026-11-10T00:00:00Z";
        engine
            .conn()
            .execute_batch(&format!(
                r#"INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO dimension (id, project_id, name) VALUES (1, 1, 'テーマ');
                 INSERT INTO dimension_value (id, dimension_id, name) VALUES (1, 1, '音');
                 INSERT INTO automation (id, project_id, name, created_at, updated_at) VALUES (1, 1, 'auto', '{at}', '{at}');
                 INSERT INTO automation_trigger (id, automation_id, enabled, name, when_kind, every_minutes, task_kind,
                                                 task_title, task_notes, next_at, order_key, created_at, updated_at)
                 VALUES (1, 1, 1, '毎朝', 'every', 60, 'fixed', '在庫を見る', 'メモ', '{at}', 'm', '{at}', '{at}');"#
            ))
            .unwrap();

        run(&engine, &dir, steps_through(143), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 143);
        // Read through the registry once the store is raised to the latest, as the registry names the
        // later steps' columns too.
        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();
        let conn = engine.conn();
        let read = || crate::store_engine::read::automation_trigger(conn, 1).unwrap().expect("the trigger");
        assert_eq!((read().priority, read().values), (None, Vec::new()), "nothing is guessed");
        conn.execute_batch(&format!(
            "UPDATE automation_trigger SET task_priority = 'medium' WHERE id = 1;
             INSERT INTO automation_trigger_value (trigger_id, dimension_id, value_id, created_at, updated_at)
             VALUES (1, 1, 1, '{at}', '{at}');"
        ))
        .unwrap();
        assert_eq!(read().priority, Some(crate::model::Priority::Medium));
        assert_eq!(read().values.iter().map(|v| (v.dimension_id, v.value_id)).collect::<Vec<_>>(), vec![(1, 1)]);
        assert!(
            conn.execute("UPDATE automation_trigger SET task_priority = 'urgent' WHERE id = 1", []).is_err(),
            "a priority is one of the three",
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v145: a trigger written at v144 has no time it could not start a run, and one written then keeps
    /// one, read back through the registry.
    #[test]
    fn a_trigger_written_before_v145_could_not_start_no_time() {
        let dir = scratch("trigger-refused");
        let engine = store_at(&dir, 144);
        let at = "2026-11-10T00:00:00Z";
        engine
            .conn()
            .execute_batch(&format!(
                r#"INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name, created_at, updated_at) VALUES (1, 1, 'auto', '{at}', '{at}');
                 INSERT INTO automation_trigger (id, automation_id, enabled, name, when_kind, every_minutes, task_kind,
                                                 task_path, next_at, order_key, created_at, updated_at)
                 VALUES (1, 1, 1, '毎朝', 'every', 60, 'file', '/tmp/next.md', '{at}', 'm', '{at}', '{at}');"#
            ))
            .unwrap();

        run(&engine, &dir, steps_through(145), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 145);
        // Read through the registry once the store is raised to the latest, as the registry names the
        // later steps' columns too.
        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();
        let read = || crate::store_engine::read::automation_trigger(engine.conn(), 1).unwrap().expect("the trigger");
        let before = read();
        assert_eq!(before.last_refused, None, "no trigger kept a time it could not start before");
        engine
            .conn()
            .execute(
                "UPDATE automation_trigger SET refused_at = ?1, refused_why = ?2 WHERE id = 1",
                [at, r#"{"code":"invalid_trigger_file_missing","message":"the file '/tmp/next.md' is not there","fields":{"path":"/tmp/next.md"}}"#],
            )
            .unwrap();
        let refused = read().last_refused.expect("kept");
        assert_eq!(refused.at.to_rfc3339_z(), at);
        assert_eq!(refused.why.code, "invalid_trigger_file_missing");
        assert_eq!(refused.why.fields.get("path").map(String::as_str), Some("/tmp/next.md"));
        assert!(
            engine.conn().execute("UPDATE automation_trigger SET refused_at = 'yesterday' WHERE id = 1", []).is_err(),
            "an instant, as every time is",
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v146: a trigger written at v145 is not waiting, and one written then keeps since when it waits,
    /// read back through the registry.
    #[test]
    fn a_trigger_written_before_v146_is_not_waiting() {
        let dir = scratch("trigger-waiting");
        let engine = store_at(&dir, 145);
        let at = "2026-11-10T00:00:00Z";
        engine
            .conn()
            .execute_batch(&format!(
                r#"INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name, created_at, updated_at) VALUES (1, 1, 'auto', '{at}', '{at}');
                 INSERT INTO automation_trigger (id, automation_id, enabled, name, when_kind, every_minutes, task_kind,
                                                 task_path, next_at, order_key, created_at, updated_at)
                 VALUES (1, 1, 1, '毎朝', 'every', 60, 'file', '/tmp/next.md', '{at}', 'm', '{at}', '{at}');"#
            ))
            .unwrap();

        run(&engine, &dir, steps_through(146), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 146);
        let read = || crate::store_engine::read::automation_trigger(engine.conn(), 1).unwrap().expect("the trigger");
        let before = read();
        assert_eq!((before.name.as_str(), before.waiting_since), ("毎朝", None), "no trigger was waiting before");
        engine.conn().execute("UPDATE automation_trigger SET waiting_since = ?1 WHERE id = 1", [at]).unwrap();
        assert_eq!(read().waiting_since.map(|since| since.to_rfc3339_z()).as_deref(), Some(at));
        assert!(
            engine.conn().execute("UPDATE automation_trigger SET waiting_since = 'yesterday' WHERE id = 1", []).is_err(),
            "an instant, as every time is",
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The ways out of one owner in display order, read the way the build screen lists them.
    fn v147_exits(conn: &rusqlite::Connection, kind: &str, owner: i64) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT name FROM automation_exit WHERE owner_kind = ?1 AND owner_id = ?2 ORDER BY order_key, id")
            .unwrap();
        stmt.query_map(rusqlite::params![kind, owner], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
    }

    /// v147: a split written while its axis moved without it is given a way out for every value it
    /// lacked, on its step and on its action, with the line inside the action that returns each, and the
    /// ways out come out in the axis's order, closed values too, a name once, the unsorted one last.
    #[test]
    fn a_split_is_given_the_ways_out_its_axis_gained_at_v147() {
        let dir = scratch("split-follows-gained");
        let engine = store_at(&dir, 146);
        let at = "2026-11-12T00:00:00Z";
        engine
            .conn()
            .execute_batch(&format!(
                r#"BEGIN;
                 INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO dimension (id, project_id, name, cardinality, applies_to, order_key, created_at, updated_at)
                 VALUES (1, 1, '作業種別', 'single', 'task', 'm', '{at}', '{at}');
                 INSERT INTO dimension_value (id, dimension_id, name, order_key, closed, created_at, updated_at)
                 VALUES (1, 1, '設計', 'b', 0, '{at}', '{at}'), (2, 1, '実装', 'a', 0, '{at}', '{at}'),
                        (3, 1, '調査', 'c', 1, '{at}', '{at}'), (4, 1, '実装', 'd', 0, '{at}', '{at}'),
                        (5, 1, '分類なし', 'e', 0, '{at}', '{at}'), (6, 1, '*', 'f', 0, '{at}', '{at}');
                 INSERT INTO automation_action (id, project_id, name, entry_step_id, builtin, builtin_dimension_id, builtin_version, order_key)
                 VALUES (1, 1, '分類で分ける', 1, 'split_by_dim', 1, 1, 'm');
                 INSERT INTO automation_action_step (id, action_id, name, builtin) VALUES (1, 1, '分類で分ける', 'split_by_dim');
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name, order_key, created_at, updated_at)
                 VALUES (1, 'action', 1, '*', 'a', '{at}', '{at}'), (2, 'action', 1, '設計', 'b', '{at}', '{at}'),
                        (3, 'action', 1, '分類なし', 'c', '{at}', '{at}'),
                        (4, 'step', 1, '*', 'a', '{at}', '{at}'), (5, 'step', 1, '設計', 'b', '{at}', '{at}'),
                        (6, 'step', 1, '分類なし', 'c', '{at}', '{at}');
                 INSERT INTO automation_edge (id, owner_kind, owner_id, from_id, exit_id, to_id, ends, exit_to_id, order_key, created_at, updated_at)
                 VALUES (1, 'action', 1, 1, 5, NULL, 'exit', 2, 'm', '{at}', '{at}'),
                        (2, 'action', 1, 1, 6, NULL, 'exit', 3, 'n', '{at}', '{at}');
                 COMMIT;"#
            ))
            .unwrap();

        run(&engine, &dir, steps_through(147), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 147);
        let conn = engine.conn();
        let wanted = ["*", "実装", "設計", "調査", "分類なし"];
        assert_eq!(v147_exits(conn, "step", 1), wanted, "the step's ways out follow the axis");
        assert_eq!(v147_exits(conn, "action", 1), wanted, "the action's ways out follow the axis");
        let mut stmt = conn
            .prepare(
                "SELECT e.id, s.name, a.name FROM automation_edge e \
                 JOIN automation_exit s ON s.id = e.exit_id AND s.owner_kind = 'step' AND s.owner_id = 1 \
                 JOIN automation_exit a ON a.id = e.exit_to_id AND a.owner_kind = 'action' AND a.owner_id = 1 \
                 WHERE e.owner_kind = 'action' AND e.owner_id = 1 AND e.from_id = 1 AND e.ends = 'exit' \
                   AND e.to_id IS NULL AND e.max_times IS NULL \
                 ORDER BY e.order_key, e.id",
            )
            .unwrap();
        let lines: Vec<(i64, String, String)> =
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|r| r.unwrap()).collect();
        let named: Vec<(&str, &str)> = lines.iter().map(|(_, s, a)| (s.as_str(), a.as_str())).collect();
        assert_eq!(
            named,
            vec![("設計", "設計"), ("分類なし", "分類なし"), ("実装", "実装"), ("調査", "調査")],
            "each way out added is returned from the step to the action, after the lines already drawn",
        );
        assert_eq!((lines[0].0, lines[1].0), (1, 2), "the lines already drawn stay");
        let edges: i64 = conn.query_row("SELECT COUNT(*) FROM automation_edge", [], |r| r.get(0)).unwrap();
        assert_eq!(edges, 4, "no line is drawn on an automation");
        let values: i64 =
            conn.query_row("SELECT COUNT(*) FROM dimension_value WHERE updated_at = ?1", [at], |r| r.get(0)).unwrap();
        assert_eq!(values, 6, "the axis is not touched");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v147: a way out its axis no longer names goes with every line hanging on it — inside the action
    /// and on an automation alike — and what it hands on; the error way out stays, and so does what a
    /// saved version holds.
    #[test]
    fn a_way_out_its_axis_no_longer_names_goes_with_its_lines_at_v147() {
        let dir = scratch("split-follows-lost");
        let engine = store_at(&dir, 146);
        let at = "2026-11-12T00:00:00Z";
        let edges_saved = r#"[{"id":4,"from_id":1,"exit_id":3,"to_id":2,"ends":"go"}]"#;
        engine
            .conn()
            .execute_batch(&format!(
                r#"BEGIN;
                 INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO dimension (id, project_id, name, cardinality, applies_to, order_key, created_at, updated_at)
                 VALUES (1, 1, '作業種別', 'single', 'task', 'm', '{at}', '{at}');
                 INSERT INTO dimension_value (id, dimension_id, name, order_key, created_at, updated_at)
                 VALUES (1, 1, '設計', 'a', '{at}', '{at}');
                 INSERT INTO automation_action (id, project_id, name, entry_step_id, builtin, builtin_dimension_id, builtin_version, order_key)
                 VALUES (1, 1, '分類で分ける', 1, 'split_by_dim', 1, 1, 'm'), (2, 1, 'mine', 2, NULL, NULL, NULL, 'n');
                 INSERT INTO automation_action_step (id, action_id, name) VALUES (1, 1, '分類で分ける'), (2, 2, 'mine');
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name, order_key, created_at, updated_at)
                 VALUES (1, 'action', 1, '*', 'a', '{at}', '{at}'), (2, 'action', 1, '設計', 'b', '{at}', '{at}'),
                        (3, 'action', 1, '企画', 'c', '{at}', '{at}'), (4, 'action', 1, '分類なし', 'd', '{at}', '{at}'),
                        (5, 'step', 1, '*', 'a', '{at}', '{at}'), (6, 'step', 1, '設計', 'b', '{at}', '{at}'),
                        (7, 'step', 1, '企画', 'c', '{at}', '{at}'), (8, 'step', 1, '分類なし', 'd', '{at}', '{at}'),
                        (9, 'action', 2, '企画', 'a', '{at}', '{at}');
                 INSERT INTO automation_port (id, owner_kind, owner_id, direction, name, kind)
                 VALUES (1, 'exit', 3, 'out', 'メモ', 'value'), (2, 'exit', 9, 'out', 'メモ', 'value');
                 INSERT INTO automation (id, project_id, name, order_key, created_at, updated_at)
                 VALUES (1, 1, '開発', 'm', '{at}', '{at}');
                 INSERT INTO automation_placement (id, automation_id, action_id, order_key, created_at, updated_at)
                 VALUES (1, 1, 1, 'm', '{at}', '{at}'), (2, 1, 2, 'n', '{at}', '{at}');
                 INSERT INTO automation_edge (id, owner_kind, owner_id, from_id, exit_id, to_id, ends, exit_to_id, order_key, created_at, updated_at)
                 VALUES (1, 'action', 1, 1, 6, NULL, 'exit', 2, 'm', '{at}', '{at}'),
                        (2, 'action', 1, 1, 7, NULL, 'exit', 3, 'n', '{at}', '{at}'),
                        (3, 'action', 1, 1, 8, NULL, 'exit', 4, 'o', '{at}', '{at}'),
                        (4, 'automation', 1, 1, 3, 2, 'go', NULL, 'm', '{at}', '{at}'),
                        (5, 'automation', 1, 1, 2, 2, 'go', NULL, 'n', '{at}', '{at}'),
                        (6, 'automation', 1, 2, 9, NULL, 'done', NULL, 'o', '{at}', '{at}');
                 INSERT INTO automation_wire (id, owner_kind, owner_id, from_id, from_exit_id, from_port_id, to_id, to_port_id)
                 VALUES (1, 'automation', 1, 1, 3, 1, 2, 0), (2, 'automation', 1, 1, 2, 0, 2, 0),
                        (3, 'automation', 1, 2, 9, 2, 1, 0);
                 INSERT INTO automation_version (id, automation_id, version, placements, cfgs, placement_steps, edges, wires, roles, created_at, updated_at)
                 VALUES (1, 1, 1, '[]', '[]', '[]', '{edges_saved}', '[]', '[]', '{at}', '{at}');
                 COMMIT;"#
            ))
            .unwrap();

        run(&engine, &dir, steps_through(147), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 147);
        let conn = engine.conn();
        let ids = |sql: &str| -> Vec<i64> {
            let mut stmt = conn.prepare(sql).unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        assert_eq!(ids("SELECT id FROM automation_exit ORDER BY id"), vec![1, 2, 4, 5, 6, 8, 9], "企画 is gone from the split alone");
        assert_eq!(ids("SELECT id FROM automation_port ORDER BY id"), vec![2], "what 企画 handed on is gone");
        assert_eq!(ids("SELECT id FROM automation_edge ORDER BY id"), vec![1, 3, 5, 6], "the lines on 企画 are gone");
        assert_eq!(ids("SELECT id FROM automation_wire ORDER BY id"), vec![2, 3], "the wire from 企画 is gone");
        let moved: i64 =
            conn.query_row("SELECT COUNT(*) FROM automation_exit WHERE updated_at <> ?1", [at], |r| r.get(0)).unwrap();
        assert_eq!(moved, 0, "the ways out left already stand in the axis's order, so none is moved");
        let saved: String = conn.query_row("SELECT edges FROM automation_version WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(saved, edges_saved, "a saved version is not touched");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v147: a split whose axis was deleted is left as it was, while one beside it with an axis follows.
    #[test]
    fn a_split_left_with_no_axis_is_not_touched_at_v147() {
        let dir = scratch("split-follows-no-axis");
        let engine = store_at(&dir, 146);
        let at = "2026-11-12T00:00:00Z";
        engine
            .conn()
            .execute_batch(&format!(
                r#"BEGIN;
                 INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO dimension (id, project_id, name, cardinality, applies_to, order_key, created_at, updated_at)
                 VALUES (1, 1, '作業種別', 'single', 'task', 'm', '{at}', '{at}');
                 INSERT INTO dimension_value (id, dimension_id, name, order_key, created_at, updated_at)
                 VALUES (1, 1, '実装', 'a', '{at}', '{at}');
                 INSERT INTO automation_action (id, project_id, name, entry_step_id, builtin, builtin_dimension_id, builtin_version, order_key)
                 VALUES (1, 1, '分類で分ける', 1, 'split_by_dim', NULL, 1, 'm'), (2, 1, '分類で分ける', 2, 'split_by_dim', 1, 1, 'n');
                 INSERT INTO automation_action_step (id, action_id, name) VALUES (1, 1, '分類で分ける'), (2, 2, '分類で分ける');
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name, order_key, created_at, updated_at)
                 VALUES (1, 'action', 1, '*', 'a', '{at}', '{at}'), (2, 'action', 1, '設計', 'b', '{at}', '{at}'),
                        (3, 'action', 1, '分類なし', 'c', '{at}', '{at}'),
                        (4, 'step', 1, '*', 'a', '{at}', '{at}'), (5, 'step', 1, '設計', 'b', '{at}', '{at}'),
                        (6, 'step', 1, '分類なし', 'c', '{at}', '{at}'),
                        (7, 'action', 2, '*', 'a', '{at}', '{at}'), (8, 'action', 2, '分類なし', 'b', '{at}', '{at}'),
                        (9, 'step', 2, '*', 'a', '{at}', '{at}'), (10, 'step', 2, '分類なし', 'b', '{at}', '{at}');
                 INSERT INTO automation_edge (id, owner_kind, owner_id, from_id, exit_id, to_id, ends, exit_to_id, order_key, created_at, updated_at)
                 VALUES (1, 'action', 1, 1, 5, NULL, 'exit', 2, 'm', '{at}', '{at}'),
                        (2, 'action', 1, 1, 6, NULL, 'exit', 3, 'n', '{at}', '{at}'),
                        (3, 'action', 2, 2, 10, NULL, 'exit', 8, 'm', '{at}', '{at}');
                 COMMIT;"#
            ))
            .unwrap();

        run(&engine, &dir, steps_through(147), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 147);
        let conn = engine.conn();
        let untouched = ["*", "設計", "分類なし"];
        assert_eq!(v147_exits(conn, "step", 1), untouched, "the split with no axis keeps its ways out");
        assert_eq!(v147_exits(conn, "action", 1), untouched);
        let moved: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM automation_exit WHERE owner_kind = 'action' AND owner_id = 1 AND updated_at <> ?1 \
                 OR owner_kind = 'step' AND owner_id = 1 AND updated_at <> ?1",
                [at],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(moved, 0);
        let lines: i64 = conn
            .query_row("SELECT COUNT(*) FROM automation_edge WHERE owner_kind = 'action' AND owner_id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(lines, 2, "nor a line inside it");
        let followed = ["*", "実装", "分類なし"];
        assert_eq!(v147_exits(conn, "step", 2), followed, "the split beside it follows its axis");
        assert_eq!(v147_exits(conn, "action", 2), followed);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v147: a store with no split is raised past it with nothing written.
    #[test]
    fn a_store_with_no_split_is_raised_past_v147_with_nothing_written() {
        let dir = scratch("split-follows-none");
        let engine = store_at(&dir, 146);
        let at = "2026-11-12T00:00:00Z";
        engine
            .conn()
            .execute_batch(&format!(
                r#"BEGIN;
                 INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO dimension (id, project_id, name, cardinality, applies_to, order_key, created_at, updated_at)
                 VALUES (1, 1, '作業種別', 'single', 'task', 'm', '{at}', '{at}');
                 INSERT INTO dimension_value (id, dimension_id, name, order_key, created_at, updated_at)
                 VALUES (1, 1, '実装', 'a', '{at}', '{at}');
                 INSERT INTO automation_action (id, project_id, name, entry_step_id, builtin, builtin_dimension_id, builtin_version, order_key)
                 VALUES (1, 1, 'タスクに着手する', 1, 'take_task', NULL, 1, 'm'), (2, 1, 'mine', 2, NULL, NULL, NULL, 'n');
                 INSERT INTO automation_action_step (id, action_id, name) VALUES (1, 1, 'タスクに着手する'), (2, 2, 'mine');
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name, order_key, created_at, updated_at)
                 VALUES (1, 'action', 1, '*', 'a', '{at}', '{at}'), (2, 'action', 1, '着手した', 'b', '{at}', '{at}'),
                        (3, 'step', 1, '*', 'a', '{at}', '{at}'), (4, 'step', 1, '着手した', 'b', '{at}', '{at}'),
                        (5, 'action', 2, '分類なし', 'a', '{at}', '{at}'), (6, 'step', 2, '設計', 'a', '{at}', '{at}');
                 INSERT INTO automation_edge (id, owner_kind, owner_id, from_id, exit_id, to_id, ends, exit_to_id, order_key, created_at, updated_at)
                 VALUES (1, 'action', 1, 1, 4, NULL, 'exit', 2, 'm', '{at}', '{at}');
                 COMMIT;"#
            ))
            .unwrap();
        let dump = |conn: &rusqlite::Connection| -> Vec<String> {
            let mut stmt = conn
                .prepare(
                    "SELECT 'x' || id || owner_kind || owner_id || name || order_key || updated_at FROM automation_exit \
                     UNION ALL SELECT 'e' || id || owner_id || exit_id || order_key || updated_at FROM automation_edge \
                     UNION ALL SELECT 'p' || id FROM automation_port UNION ALL SELECT 'w' || id FROM automation_wire \
                     ORDER BY 1",
                )
                .unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        let before = dump(engine.conn());

        run(&engine, &dir, steps_through(147), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 147);
        assert_eq!(dump(engine.conn()), before, "nothing is written");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v143: a store with no automation is raised past it with nothing written.
    #[test]
    fn a_store_with_no_automation_is_raised_past_v143_with_nothing_written() {
        let dir = scratch("trigger-classify-empty");
        let engine = store_at(&dir, 142);

        run(&engine, &dir, steps_through(143), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 143);
        let count = |table: &str| -> i64 {
            engine.conn().query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap()
        };
        assert_eq!(count("automation_trigger"), 0);
        assert_eq!(count("automation_trigger_value"), 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v144: an automation, a saved version and a launch written at v143 are kept as they were, each with
    /// no run limit — read back through the registry — and each may then carry one.
    #[test]
    fn an_automation_a_version_and_a_launch_have_no_run_limit_until_given_one_at_v144() {
        let dir = scratch("run-limit");
        let engine = store_at(&dir, 143);
        let at = "2026-11-10T00:00:00Z";
        engine
            .conn()
            .execute_batch(&format!(
                r#"INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name, notes, order_key, created_at, updated_at)
                 VALUES (1, 1, 'auto', 'メモ', 'a0', '{at}', '{at}');
                 INSERT INTO automation_version (id, automation_id, version, placements, cfgs, placement_steps,
                                                 edges, wires, roles, created_at, updated_at)
                 VALUES (1, 1, 1, '[]', '[]', '[]', '[]', '[]', '[]', '{at}', '{at}');
                 INSERT INTO automation_launch (id, automation_id, project_id, status, started_by_kind,
                                                created_at, updated_at)
                 VALUES (1, 1, 1, 'running', 'human', '{at}', '{at}');"#
            ))
            .unwrap();

        run(&engine, &dir, steps_through(144), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 144);
        let automation = crate::store_engine::read::automation(engine.conn(), 1).unwrap().expect("the automation");
        assert_eq!((automation.name.as_str(), automation.notes.as_str(), automation.run_limit), ("auto", "メモ", None));
        let version = crate::store_engine::read::automation_version_latest(engine.conn(), 1)
            .unwrap()
            .expect("the version");
        assert_eq!((version.version, version.roles.as_str(), version.run_limit), (1, "[]", None));
        let launch = crate::store_engine::read::automation_launch(engine.conn(), 1).unwrap().expect("the launch");
        assert_eq!(
            (launch.status, launch.started_by_kind, launch.run_limit),
            (crate::model::AutomationLaunchStatus::Running, Some(crate::model::ActorKind::Human), None),
        );
        engine
            .conn()
            .execute_batch(
                "UPDATE automation SET run_limit = 3 WHERE id = 1;
                 UPDATE automation_version SET run_limit = 3 WHERE id = 1;
                 UPDATE automation_launch SET run_limit = 2 WHERE id = 1;",
            )
            .unwrap();
        let launch = crate::store_engine::read::automation_launch(engine.conn(), 1).unwrap().expect("the launch");
        assert_eq!(launch.run_limit, Some(2));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v139: a store with no automation is raised past it with nothing written.
    #[test]
    fn a_store_with_no_automation_is_raised_past_v139_with_nothing_written() {
        let dir = scratch("trigger-hands-on-empty");
        let engine = store_at(&dir, 138);

        run(&engine, &dir, steps_through(139), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 139);
        let count = |table: &str| -> i64 {
            engine.conn().query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap()
        };
        assert_eq!(count("automation_trigger"), 0);
        assert_eq!(count("automation_run"), 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v138: a store with no automation is raised past it with nothing written.
    #[test]
    fn a_store_with_no_automation_is_raised_past_v138_with_nothing_written() {
        let dir = scratch("take-task-none-gone-empty");
        let engine = store_at(&dir, 137);

        run(&engine, &dir, steps_through(138), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 138);
        let count = |table: &str| -> i64 {
            engine.conn().query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap()
        };
        for table in ["automation_action", "automation_exit", "automation_edge", "automation_cfg", "automation_version"] {
            assert_eq!(count(table), 0, "{table}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v134: a store with no automation is raised past it with nothing written.
    #[test]
    fn a_store_with_no_automation_is_raised_past_v134_with_nothing_written() {
        let dir = scratch("automation-role-start-back-empty");
        let engine = store_at(&dir, 133);

        run(&engine, &dir, steps_through(134), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 134);
        let count = |table: &str| -> i64 {
            engine.conn().query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap()
        };
        assert_eq!(count("automation_role"), 0);
        assert_eq!(count("automation_version"), 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 40 → 41 → v134: an automation written at v117, whose entry takes a task and whose line for a task
    /// taken goes on to a placement, ends with its one role starting on the entry — in the draft and in
    /// the newest saved version — where v127 and v132 alone left it starting one placement on.
    #[test]
    fn an_automation_raised_from_v117_ends_with_its_role_starting_on_the_built_in_that_takes_a_task() {
        let dir = scratch("automation-role-start-through");
        let engine = store_at(&dir, 117);
        let at = "2026-11-07T00:00:00Z";
        engine
            .conn()
            .execute_batch(&format!(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation_action (id, project_id, name, builtin, builtin_version, order_key)
                 VALUES (1, NULL, 'タスクに着手する', 'take_task', 1, 'm'), (2, 1, '実装', NULL, NULL, 'n');
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name, order_key)
                 VALUES (1, 'action', 1, '着手できるタスクが無い', 'm'), (2, 'action', 1, '着手した', 'n');
                 INSERT INTO automation (id, project_id, name, order_key, created_at, updated_at)
                 VALUES (1, 1, '開発', 'm', '{at}', '{at}');
                 INSERT INTO automation_placement (id, automation_id, action_id, order_key, created_at, updated_at)
                 VALUES (1, 1, 1, 'm', '{at}', '{at}'), (2, 1, 2, 'n', '{at}', '{at}');
                 UPDATE automation SET entry_placement_id = 1 WHERE id = 1;
                 INSERT INTO automation_edge (id, owner_kind, owner_id, from_id, exit_id, to_id, ends, order_key, created_at, updated_at)
                 VALUES (1, 'automation', 1, 1, 1, NULL, 'done', 'm', '{at}', '{at}'),
                        (2, 'automation', 1, 1, 2, 2, 'go', 'n', '{at}', '{at}');
                 INSERT INTO automation_version (id, automation_id, version, entry_placement_id, placements, cfgs, placement_steps, edges, wires, roles, created_at, updated_at)
                 VALUES (1, 1, 1, 1,
                         '[{{\"id\":1,\"automation_id\":1,\"action_id\":1}},{{\"id\":2,\"automation_id\":1,\"action_id\":2}}]',
                         '[]', '[]',
                         '[{{\"from_id\":1,\"exit_id\":1,\"to_id\":null,\"ends\":\"done\"}},{{\"from_id\":1,\"exit_id\":2,\"to_id\":2,\"ends\":\"go\"}}]',
                         '[]', '[]', '{at}', '{at}');"
            ))
            .unwrap();

        run(&engine, &dir, steps_through(133), &mut crate::progress::ignore).unwrap();
        let draft_start = |engine: &StoreEngine| -> Option<i64> {
            engine
                .conn()
                .query_row("SELECT entry_placement_id FROM automation_role WHERE automation_id = 1", [], |r| r.get(0))
                .unwrap()
        };
        let saved_start = |engine: &StoreEngine| -> serde_json::Value {
            let roles: String = engine
                .conn()
                .query_row("SELECT roles FROM automation_version WHERE id = 1", [], |r| r.get(0))
                .unwrap();
            serde_json::from_str::<Vec<serde_json::Value>>(&roles).unwrap()[0]["entry_placement_id"].clone()
        };
        assert_eq!(draft_start(&engine), Some(2), "41 left the role starting one placement on");
        assert_eq!(saved_start(&engine), serde_json::json!(2));

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        assert_eq!(draft_start(&engine), Some(1), "the role starts on the built-in that takes a task");
        assert_eq!(saved_start(&engine), serde_json::json!(1), "and so does the newest version's");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v125: a store from before it seeks a run's steps and its copy of the automation by `run_id`,
    /// rather than scanning both tables for every run it reads. (The open already lays the indexes down
    /// from `schema::EXTRA_SQL`; the step is what moves the version, as at v28.)
    #[test]
    fn a_runs_steps_and_def_are_indexed_by_run_from_v125() {
        let dir = scratch("automation-run-indexes");
        let engine = store_at(&dir, 124);
        let indexed = |name: &str| -> i64 {
            engine
                .conn()
                .query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?1", [name], |r| {
                    r.get(0)
                })
                .unwrap()
        };

        run(&engine, &dir, steps_through(165), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 165);
        assert_eq!(indexed("automation_run_step_by_run"), 1);
        assert_eq!(indexed("automation_run_def_by_run"), 1);
        let plan = |sql: &str| -> String {
            let mut stmt = engine.conn().prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let rows = stmt.query_map([], |r| r.get::<_, String>(3)).unwrap();
            rows.map(|r| r.unwrap()).collect::<Vec<_>>().join("\n")
        };
        let steps = plan("SELECT id FROM automation_run_step WHERE run_id = 1 ORDER BY seq, id");
        assert!(steps.contains("automation_run_step_by_run"), "a run's steps are sought by run: {steps}");
        assert!(!steps.contains("TEMP B-TREE"), "and come back in order without a sort: {steps}");
        let def = plan("SELECT id FROM automation_run_def WHERE run_id = 1");
        assert!(def.contains("automation_run_def_by_run"), "a run's copy is sought by run: {def}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v112: a round written before the step was filed as nothing, and the column points at a task.
    #[test]
    fn a_round_written_before_v112_names_no_incident() {
        let dir = scratch("run-task-incident");
        let engine = store_at(&dir, 111);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO task (id, title, status, project_id) VALUES (1, 'work', 'todo', 1), (2, 'incident', 'todo', 1);
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'failed');
                 INSERT INTO automation_run_task (id, run_id, seq, task_id) VALUES (1, 1, 1, 1);",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let incident: Option<i64> = engine
            .conn()
            .query_row("SELECT incident_task_id FROM automation_run_task WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(incident, None, "no round was filed as a task before");
        engine
            .conn()
            .execute("UPDATE automation_run_task SET incident_task_id = 2 WHERE id = 1", [])
            .unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v111: a trigger written before the step keeps its kind and has no condition, the column admits
    /// `tasks` beside `every` and `idle`, and a condition is written in the two new columns.
    #[test]
    fn a_trigger_written_before_v111_keeps_its_kind_and_tasks_is_admitted() {
        let dir = scratch("automation-trigger-tasks");
        let engine = store_at(&dir, 110);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name, trigger_when_kind, trigger_every_minutes, \
                     trigger_task_kind, trigger_task_title, trigger_task_notes, trigger_next_at) \
                     VALUES (1, 1, 'work', 'idle', NULL, 'fixed', 'look', '', '2026-11-07T00:00:00Z');",
            )
            .unwrap();

        run(&engine, &dir, steps_through(111), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 111);
        let kept: (Option<String>, Option<String>, Option<i64>) = engine
            .conn()
            .query_row(
                "SELECT trigger_when_kind, trigger_condition_filter, trigger_condition_below FROM automation WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(kept, (Some("idle".into()), None, None), "kept its kind, with no condition");
        let refused = engine.conn().execute("UPDATE automation SET trigger_when_kind = 'hourly' WHERE id = 1", []);
        assert!(refused.is_err(), "a kind not declared is refused");
        engine
            .conn()
            .execute(
                "UPDATE automation SET trigger_when_kind = 'tasks', trigger_condition_filter = 'status:todo', \
                     trigger_condition_below = 3 WHERE id = 1",
                [],
            )
            .unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v114: a trigger written before the step keeps its kind and has no script, the column admits
    /// `script` beside the others, and a script is written in the three new columns.
    #[test]
    fn a_trigger_written_before_v114_keeps_its_kind_and_script_is_admitted() {
        let dir = scratch("automation-trigger-script");
        let engine = store_at(&dir, 113);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name, trigger_when_kind, trigger_every_minutes, \
                     trigger_condition_filter, trigger_condition_below, trigger_task_kind, trigger_task_title, \
                     trigger_task_notes, trigger_next_at) \
                     VALUES (1, 1, 'work', 'tasks', NULL, 'status:todo', 3, 'fixed', 'look', '', '2026-11-07T00:00:00Z');",
            )
            .unwrap();

        run(&engine, &dir, steps_through(114), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 114);
        let kept: (Option<String>, Option<String>, String, Option<i64>) = engine
            .conn()
            .query_row(
                "SELECT trigger_when_kind, trigger_script_program, trigger_script_args, trigger_script_timeout_minutes \
                     FROM automation WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(kept, (Some("tasks".into()), None, String::new(), None), "kept its kind, with no script");
        let refused = engine.conn().execute("UPDATE automation SET trigger_when_kind = 'hourly' WHERE id = 1", []);
        assert!(refused.is_err(), "a kind not declared is refused");
        engine
            .conn()
            .execute(
                "UPDATE automation SET trigger_when_kind = 'script', trigger_script_program = '/usr/local/bin/judge', \
                     trigger_script_args = '[]', trigger_script_timeout_minutes = 30 WHERE id = 1",
                [],
            )
            .unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v115: a trigger written before the step keeps `fixed` with its title and notes and has neither a
    /// file nor a program, the column admits `file` and `script` beside `fixed`, and each is written in
    /// its new columns.
    #[test]
    fn a_trigger_written_before_v115_keeps_its_task_and_file_and_script_are_admitted() {
        let dir = scratch("automation-trigger-task");
        let engine = store_at(&dir, 114);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name, trigger_when_kind, trigger_every_minutes, \
                     trigger_task_kind, trigger_task_title, trigger_task_notes, trigger_next_at) \
                     VALUES (1, 1, 'work', 'every', 60, 'fixed', 'look', 'notes', '2026-11-07T00:00:00Z');",
            )
            .unwrap();

        run(&engine, &dir, steps_through(115), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 115);
        type Kept = (Option<String>, Option<String>, Option<String>, Option<String>, Option<String>, String, Option<i64>);
        let kept: Kept = engine
            .conn()
            .query_row(
                "SELECT trigger_task_kind, trigger_task_title, trigger_task_notes, trigger_task_path, \
                     trigger_task_script_program, trigger_task_script_args, trigger_task_script_timeout_minutes \
                     FROM automation WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            )
            .unwrap();
        assert_eq!(
            kept,
            (Some("fixed".into()), Some("look".into()), Some("notes".into()), None, None, String::new(), None),
            "kept its task, with neither a file nor a program"
        );
        let refused = engine.conn().execute("UPDATE automation SET trigger_task_kind = 'weekly' WHERE id = 1", []);
        assert!(refused.is_err(), "a kind not declared is refused");
        engine
            .conn()
            .execute(
                "UPDATE automation SET trigger_task_kind = 'file', trigger_task_title = NULL, trigger_task_notes = NULL, \
                     trigger_task_path = '/tmp/task.md' WHERE id = 1",
                [],
            )
            .unwrap();
        engine
            .conn()
            .execute(
                "UPDATE automation SET trigger_task_kind = 'script', trigger_task_path = NULL, \
                     trigger_task_script_program = '/usr/local/bin/write-task', trigger_task_script_args = '[]', \
                     trigger_task_script_timeout_minutes = 30 WHERE id = 1",
                [],
            )
            .unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v116: a trigger written before the step is called '' and names no role, an automation with no
    /// trigger has neither, and a role of the automation can be named.
    #[test]
    fn a_trigger_written_before_v116_is_called_blank_and_names_no_role() {
        let dir = scratch("automation-trigger-name");
        let engine = store_at(&dir, 115);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name, trigger_when_kind, trigger_every_minutes, \
                     trigger_task_kind, trigger_task_title, trigger_task_notes, trigger_next_at) \
                     VALUES (1, 1, 'work', 'every', 60, 'fixed', 'look', 'notes', '2026-11-07T00:00:00Z');
                 INSERT INTO automation (id, project_id, name) VALUES (2, 1, 'still');",
            )
            .unwrap();

        run(&engine, &dir, steps_through(116), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 116);
        let kept = |id: i64| -> (Option<String>, Option<i64>) {
            engine
                .conn()
                .query_row("SELECT trigger_name, trigger_role_id FROM automation WHERE id = ?1", [id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .unwrap()
        };
        assert_eq!(kept(1), (Some(String::new()), None), "a trigger already there is called blank, with no role");
        assert_eq!(kept(2), (None, None), "no trigger, no name");
        engine
            .conn()
            .execute_batch(
                "INSERT INTO automation_role (id, automation_id, name) VALUES (1, 1, 'reviewer');
                 UPDATE automation SET trigger_name = 'every hour', trigger_role_id = 1 WHERE id = 1;",
            )
            .unwrap();
        assert_eq!(kept(1), (Some("every hour".into()), Some(1)));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v85: every built-in an upgrade brings in, and every run's copy of one, is version 1 — the one
    /// definition there was — and an action a person wrote is left with none.
    #[test]
    fn every_builtin_already_written_is_version_one() {
        let dir = scratch("builtin-version");
        let engine = store_at(&dir, 84);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation_action (id, name, builtin) VALUES (1, 'worktree を切る', 'cut_worktree'), (2, 'mine', NULL);
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'cut');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'running');
                 INSERT INTO automation_run_def (id, run_id, name, prompt, builtin, cfg) VALUES
                     (1, 1, 'worktree を切る', NULL, 'cut_worktree', '[]'),
                     (2, 1, 'work', 'work on it', NULL, '[]');",
            )
            .unwrap();

        run(&engine, &dir, steps_through(165), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 165);
        let versions = |table: &str| -> Vec<Option<i64>> {
            let mut stmt =
                engine.conn().prepare(&format!("SELECT builtin_version FROM {table} ORDER BY id")).unwrap();
            stmt.query_map([], |r| r.get::<_, Option<i64>>(0)).unwrap().map(|v| v.unwrap()).collect()
        };
        assert_eq!(versions("automation_action"), vec![Some(1), None], "a person's action has no version");
        assert_eq!(versions("automation_run_def"), vec![Some(1), None], "nor does an agent's step");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v84: every value an upgrade brings in arrives undated — no reopen is invented for it, so no task
    /// reserved before the upgrade is told a value was reopened under it — and the column takes an
    /// instant and nothing else.
    #[test]
    fn every_value_arrives_without_a_reopen_date() {
        let dir = scratch("dimension-value-closed-changed-at");
        let engine = store_at(&dir, 83);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO dimension (id, project_id, name, cardinality, ordered, role, applies_to, order_key)
                     VALUES (1, 1, 'リリース', 'single', 1, 'closable', 'both', 'a0');
                 INSERT INTO dimension_value (id, dimension_id, name, order_key, slug, closed, updated_at)
                     VALUES (1, 1, 'v1', 'a0', 'v1', 0, '2026-09-27T00:00:00Z');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let at: Option<String> = engine
            .conn()
            .query_row("SELECT closed_changed_at FROM dimension_value WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(at, None, "an edit is not a reopen, so nothing is guessed from updated_at");
        assert!(
            engine
                .conn()
                .execute("UPDATE dimension_value SET closed_changed_at = 'yesterday' WHERE id = 1", [])
                .is_err(),
            "only an instant goes in"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v60 in full: every ending lands on the word for what happened (`AMB-D-955`). A finished run is
    /// `completed`, one a person stopped is `canceled` with no reason, and every other stop is `failed`
    /// with the reason it had — or with none, where the row never said which of three it was. What is
    /// still going is untouched, and the retired words are refused on the way in.
    #[test]
    fn a_run_s_ending_lands_on_the_word_for_what_happened() {
        let dir = scratch("run-endings");
        let engine = store_at(&dir, 59);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'A');
                 INSERT INTO automation_run (id, automation_id, project_id, status, stopped_reason) VALUES
                     (1, 1, 1, 'done',    NULL),
                     (2, 1, 1, 'stopped', 'by_human'),
                     (3, 1, 1, 'stopped', 'crashed'),
                     (4, 1, 1, 'stopped', NULL),
                     (5, 1, 1, 'running', NULL),
                     (6, 1, 1, 'paused',  NULL);",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let after: Vec<(String, Option<String>)> = {
            let conn = engine.conn();
            let mut stmt =
                conn.prepare("SELECT status, stopped_reason FROM automation_run ORDER BY id").unwrap();
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            rows.filter_map(|r| r.ok()).collect()
        };
        let said = |status: &str, reason: Option<&str>| (status.to_string(), reason.map(str::to_string));
        assert_eq!(
            after,
            vec![
                said("completed", None),
                said("canceled", None),
                said("failed", Some("crashed")),
                said("failed", None),
                said("running", None),
                said("paused", None),
            ],
        );

        let declared = declared_sql(&engine, "automation_run");
        assert!(
            declared.contains("CHECK(status IN ('', 'running', 'paused', 'completed', 'failed', 'canceled'))"),
            "the status set is the new one: {declared}"
        );
        for retired in [
            "UPDATE automation_run SET status = 'stopped' WHERE id = 5",
            "UPDATE automation_run SET status = 'done' WHERE id = 5",
            "UPDATE automation_run SET stopped_reason = 'by_human' WHERE id = 3",
        ] {
            assert!(engine.conn().execute(retired, []).is_err(), "refused on the way in: {retired}");
        }
        engine
            .conn()
            .execute("UPDATE automation_run SET stopped_reason = 'halted' WHERE id = 4", [])
            .expect("the reason a halt now writes goes in");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v95 in full: the reason set admits `failed_check`, the run gains `stopped_detail`, and the
    /// reasons already written are kept.
    #[test]
    fn the_run_that_failed_the_check_gets_a_reason_and_a_detail_the_columns_accept() {
        let dir = scratch("run-failed-check");
        let engine = store_at(&dir, 94);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'A');
                 INSERT INTO automation_run (id, automation_id, project_id, status, stopped_reason) VALUES
                     (1, 1, 1, 'failed', 'left_task_open');",
            )
            .unwrap();

        run(&engine, &dir, steps_through(95), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 95);
        let (kept, detail): (String, Option<String>) = engine
            .conn()
            .query_row("SELECT stopped_reason, stopped_detail FROM automation_run WHERE id = 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(kept, "left_task_open", "a reason already written stays");
        assert_eq!(detail, None, "and no run already there carries a detail");
        engine
            .conn()
            .execute(
                "UPDATE automation_run SET stopped_reason = 'failed_check', stopped_detail = 'no entry' \
                 WHERE id = 1",
                [],
            )
            .expect("the reason and the detail a run that failed the check writes go in");
        assert!(
            engine
                .conn()
                .execute("UPDATE automation_run SET stopped_reason = 'gave_up' WHERE id = 1", [])
                .is_err(),
            "and the set is still closed",
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v69 in full: the reason set admits `left_task_open`, and the reasons already written are kept.
    #[test]
    fn the_run_that_left_its_task_open_gets_a_reason_the_column_accepts() {
        let dir = scratch("run-left-task-open");
        let engine = store_at(&dir, 68);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'A');
                 INSERT INTO automation_run (id, automation_id, project_id, status, stopped_reason) VALUES
                     (1, 1, 1, 'failed', 'halted');",
            )
            .unwrap();

        run(&engine, &dir, steps_through(69), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 69);
        let kept: String = engine
            .conn()
            .query_row("SELECT stopped_reason FROM automation_run WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, "halted", "a reason already written stays");
        engine
            .conn()
            .execute("UPDATE automation_run SET stopped_reason = 'left_task_open' WHERE id = 1", [])
            .expect("the reason a run that went on with its task open writes goes in");
        assert!(
            engine
                .conn()
                .execute("UPDATE automation_run SET stopped_reason = 'gave_up' WHERE id = 1", [])
                .is_err(),
            "and the set is still closed",
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v52 in full: the reason set admits `no_way_on`, and the rows are left alone — no store can be
    /// carrying a value its column never accepted (`AMB-T-5296` wrote the variant and not the
    /// `CHECK`, so the write was refused wherever it was tried).
    #[test]
    fn the_run_with_nowhere_to_go_gets_a_reason_the_column_accepts() {
        let dir = scratch("run-no-way-on");
        let engine = store_at(&dir, 51);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'A');
                 INSERT INTO automation_run (id, automation_id, project_id, status, stopped_reason) VALUES
                     (1, 1, 1, 'stopped', 'by_human');",
            )
            .unwrap();

        // Stop at v52: v60 renames both sets, and the whole chain would be proving that step.
        run(&engine, &dir, steps_through(52), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 52);
        let declared = declared_sql(&engine, "automation_run");
        assert!(
            declared.contains(
                "CHECK(stopped_reason IN ('crashed', 'max_times', 'no_agent', 'by_human', 'no_way_on'))"
            ),
            "the set is the new one: {declared}"
        );
        engine
            .conn()
            .execute("UPDATE automation_run SET stopped_reason = 'no_way_on' WHERE id = 1", [])
            .expect("the ending the watch writes goes in");
        assert!(
            engine
                .conn()
                .execute("UPDATE automation_run SET stopped_reason = 'gave_up' WHERE id = 1", [])
                .is_err(),
            "and the set is still closed",
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v51 in full: the closed set loses `queued`, and the runs that were sitting in it are stopped
    /// as crashes (`AMB-D-947`). That is the answer the startup sweep already gave them, and it is
    /// the only honest one left — nothing promotes a run any more, so a row left `queued` would hold
    /// its automation undeletable for as long as the store lived. Every other state is untouched,
    /// and the empty status a row caught mid-create carries is left where it is.
    #[test]
    fn the_runs_that_were_waiting_for_a_lane_are_stopped_and_the_value_goes() {
        let dir = scratch("run-queue-away");
        let engine = store_at(&dir, 50);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'A');
                 INSERT INTO automation_run (id, automation_id, project_id, status, created_at, updated_at) VALUES
                     (1, 1, 1, 'queued',  '2025-12-01T00:00:00Z', '2025-12-01T00:00:00Z'),
                     (2, 1, 1, 'running', '2025-12-01T00:00:00Z', '2025-12-01T00:00:00Z'),
                     (3, 1, 1, 'done',    '2025-12-01T00:00:00Z', '2025-12-01T00:00:00Z'),
                     (4, 1, 1, '',        '',                     '');",
            )
            .unwrap();

        // Stop at v51: v60 renames the endings, and the whole chain would be proving that step.
        run(&engine, &dir, steps_through(51), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 51);
        let after: Vec<(i64, String, Option<String>, Option<String>)> = {
            let conn = engine.conn();
            let mut stmt = conn
                .prepare("SELECT id, status, stopped_reason, ended_at FROM automation_run ORDER BY id")
                .unwrap();
            let rows =
                stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
            rows.filter_map(|r| r.ok()).collect()
        };
        assert_eq!(after[0].1, "stopped", "the one that was waiting");
        assert_eq!(after[0].2.as_deref(), Some("crashed"));
        assert!(after[0].3.is_some(), "and it is over, so it has an end");
        assert_eq!(
            after[1..].iter().map(|r| r.1.as_str()).collect::<Vec<_>>(),
            vec!["running", "done", ""],
            "nothing else is touched",
        );

        let declared = declared_sql(&engine, "automation_run");
        assert!(
            declared.contains("CHECK(status IN ('', 'running', 'paused', 'done', 'stopped'))"),
            "the closed set is the new one: {declared}"
        );
        assert!(
            engine
                .conn()
                .execute("UPDATE automation_run SET status = 'queued' WHERE id = 2", [])
                .is_err(),
            "and the retired value is refused on the way in, not merely absent"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v49 in full: the split each project was held at lands on every one of that project's panes as
    /// a size, and the three fields that said it go with the write (`AMB-D-939`). A project nobody
    /// answered for leaves its panes at the whole page, and a count this build has no size for is let
    /// go rather than rounded to one.
    #[test]
    fn the_split_a_project_was_held_at_lands_on_each_of_its_panes() {
        let dir = scratch("pane-sizes");
        let engine = store_at(&dir, 48);
        engine
            .set_meta(
                "talk.layout",
                Some(
                    r#"{"project":1,"splits":{"1":{"count":2,"orient":"down"},"2":{"count":6},
                        "4":{"count":5}},
                        "panes":[{"id":"a","project":1},{"id":"b","project":1},
                                 {"id":"c","project":2},{"id":"d","project":3},
                                 {"id":"e","project":4}]}"#,
                ),
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        let kept = engine.get_meta("talk.layout").unwrap().expect("the arrangement");
        let row: serde_json::Value = serde_json::from_str(&kept).unwrap();
        let size = |at: usize| row["panes"][at]["size"].as_str().unwrap().to_string();
        assert_eq!(size(0), "half-down", "two panes laid down the page is half of it, that way round");
        assert_eq!(size(1), "half-down", "and so is the pane beside it — one answer, two panes");
        assert_eq!(size(2), "sixth");
        assert_eq!(size(3), "whole", "a project nobody answered for is one pane to a page");
        assert_eq!(size(4), "whole", "and so is a count this build has no size for");
        assert!(!kept.contains("splits"), "the answers are on the panes now: {kept}");
        assert!(!kept.contains("count"), "{kept}");
        assert!(!kept.contains("orient"), "{kept}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The one split an older build wrote for the whole face is folded in under the project the face
    /// was on — the fold `crate::frames` did on every read until this step took it over. A row naming
    /// no project has nowhere to put it, and lets it go.
    #[test]
    fn the_one_split_an_older_build_wrote_lands_under_the_project_it_was_set_on() {
        let dir = scratch("pane-sizes-older");
        let engine = store_at(&dir, 48);
        engine
            .set_meta(
                "talk.layout",
                Some(r#"{"count":4,"project":2,"panes":[{"id":"a","project":2}]}"#),
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        let kept = engine.get_meta("talk.layout").unwrap().expect("the arrangement");
        let row: serde_json::Value = serde_json::from_str(&kept).unwrap();
        assert_eq!(row["panes"][0]["size"].as_str(), Some("quarter"));
        assert!(!kept.contains("count"), "{kept}");
    }

    /// A row that names no project has nowhere to put its one split: a count with nothing to hold it
    /// against is not an answer about anything, so the pane comes out at the whole page.
    #[test]
    fn a_split_with_no_project_to_hold_it_is_let_go() {
        let dir = scratch("pane-sizes-no-project");
        let engine = store_at(&dir, 48);
        engine.set_meta("talk.layout", Some(r#"{"count":4,"panes":[{"id":"a","project":2}]}"#)).unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        let kept = engine.get_meta("talk.layout").unwrap().expect("the arrangement");
        let row: serde_json::Value = serde_json::from_str(&kept).unwrap();
        assert_eq!(row["panes"][0]["size"].as_str(), Some("whole"));
    }

    /// v75 enters an action with steps and no entry at the first of its steps, by order key and then by
    /// row id, and leaves alone an action with no step and one that already has an entry.
    #[test]
    fn an_action_with_steps_is_entered_at_the_first_of_them() {
        let dir = scratch("enter-each-action");
        let engine = store_at(&dir, 74);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO automation_action (id, name) VALUES
                     (1, 'no entry'), (2, 'tied keys'), (3, 'entered'), (4, 'empty');
                 INSERT INTO automation_action_step (id, action_id, name, order_key) VALUES
                     (11, 1, 'second', 'b0'), (12, 1, 'first', 'a0'),
                     (22, 2, 'later row', 'a0'), (21, 2, 'earlier row', 'a0'),
                     (31, 3, 'first', 'a0'), (32, 3, 'chosen', 'b0');
                 UPDATE automation_action SET entry_step_id = 32 WHERE id = 3;",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        let entry = |id: i64| -> Option<i64> {
            engine
                .conn()
                .query_row("SELECT entry_step_id FROM automation_action WHERE id = ?1", [id], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(entry(1), Some(12), "the lowest order key");
        assert_eq!(entry(2), Some(21), "the lower row id where the keys tie");
        assert_eq!(entry(3), Some(32), "an entry already chosen is kept");
        assert_eq!(entry(4), None, "an action with no step has nothing to enter at");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v74 gives every unnamed way out the done way out's name — on the rows and in a run's copies — and
    /// gives the one whose owner already had a way out of that name one of its own instead.
    #[test]
    fn every_way_out_is_named_and_a_taken_name_is_not_taken_twice() {
        let dir = scratch("name-the-ways-out");
        let engine = store_at(&dir, 70);
        engine
            .conn()
            .execute_batch(
                r#"INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'A');
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name) VALUES
                     (21, 'step', 11, NULL), (22, 'step', 11, '*'),
                     (23, 'step', 12, NULL), (24, 'step', 12, '完了');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'running');
                 INSERT INTO automation_run_def (id, run_id, name, agent, exits, ins, cfg) VALUES
                     (81, 1, '書く', 'claude', '[{"id":21,"name":null,"outs":[]},{"id":22,"name":"*","outs":[]}]', '[]', '[]'),
                     (82, 1, '直す', 'claude', '[{"id":23,"outs":[]},{"id":24,"name":"完了","outs":[]}]', '[]', '[]');"#,
            )
            .unwrap();

        run(&engine, &dir, steps_through(165), &mut crate::progress::ignore).unwrap();

        let name = |id: i64| -> Option<String> {
            engine
                .conn()
                .query_row("SELECT name FROM automation_exit WHERE id = ?1", [id], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(name(21).as_deref(), Some("完了"));
        assert_eq!(name(22).as_deref(), Some("*"), "the error way out keeps its name");
        assert_eq!(name(23).as_deref(), Some("完了 (23)"), "its owner already had a 完了");
        assert_eq!(name(24).as_deref(), Some("完了"));

        let copy = |id: i64| -> Vec<String> {
            let json: String = engine
                .conn()
                .query_row("SELECT exits FROM automation_run_def WHERE id = ?1", [id], |r| r.get(0))
                .unwrap();
            let exits: Vec<crate::model::RunDefExit> = serde_json::from_str(&json).expect("today's shape");
            exits.into_iter().map(|e| e.name).collect()
        };
        assert_eq!(copy(81), vec!["完了".to_string(), "*".to_string()]);
        assert_eq!(copy(82), vec!["完了 (23)".to_string(), "完了".to_string()]);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v148: an ended run lets go of its steps, their values and attachments and its copies of the
    /// definitions, and keeps its own row, its rounds, what they passed on and the files on the run. A run
    /// still going keeps everything; a value it holds that was handed on from a step going is cut loose,
    /// and a task or a comment that named such a step keeps its row and forgets the step.
    #[test]
    fn an_ended_run_lets_go_of_its_steps_at_v148() {
        let dir = scratch("ended-run-lets-go");
        let engine = store_at(&dir, 147);
        let at = "2026-11-15T00:00:00Z";
        let hash = "a".repeat(64);
        engine
            .conn()
            .execute_batch(&format!(
                r#"BEGIN;
                 INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'A');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES
                     (1, 1, 1, 'completed'), (2, 1, 1, 'failed'), (3, 1, 1, 'canceled'),
                     (4, 1, 1, 'running'), (5, 1, 1, 'paused');
                 INSERT INTO automation_run_task (id, run_id, seq) VALUES (101, 1, 1), (104, 4, 1);
                 INSERT INTO automation_run_pass (id, run_id, run_task_id) VALUES (1, 1, 101);
                 INSERT INTO automation_run_def (id, run_id, name) VALUES
                     (10, 1, '書く'), (20, 2, '書く'), (30, 3, '書く'), (40, 4, '書く'), (50, 5, '書く');
                 INSERT INTO automation_run_step (id, run_id, run_def_id, run_task_id, seq, status) VALUES
                     (11, 1, 10, 101, 1, 'done'), (12, 1, 10, NULL, 2, 'done'), (21, 2, 20, NULL, 1, 'failed'),
                     (31, 3, 30, NULL, 1, 'stopped'), (41, 4, 40, 104, 1, 'done'), (51, 5, 50, NULL, 1, 'done');
                 INSERT INTO attachment (id, target_type, target_id, kind, blob_hash, filename, created_at, updated_at) VALUES
                     (201, 'automation_run_step', 11, 'blob', '{hash}', 'step.txt', '{at}', '{at}'),
                     (202, 'automation_run', 1, 'blob', '{hash}', 'run.txt', '{at}', '{at}'),
                     (203, 'automation_run_step', 41, 'blob', '{hash}', 'going.txt', '{at}', '{at}'),
                     (204, 'automation_run_step', 21, 'blob', '{hash}', 'failed.txt', '{at}', '{at}');
                 INSERT INTO search_doc (id, owner_kind, owner_id, field, norm) VALUES
                     (1, 'attachment', 201, 'filename', 'step.txt'), (2, 'attachment', 202, 'filename', 'run.txt'),
                     (3, 'attachment', 203, 'filename', 'going.txt'), (4, 'attachment', 204, 'filename', 'failed.txt');
                 INSERT INTO automation_run_value (id, run_step_id, direction, port_id, kind, value, attachment_id, from_run_step_id) VALUES
                     (1, 11, 'out', 1, 'value', 'x', NULL, NULL),
                     (2, 12, 'in', 1, 'file', NULL, 201, 11),
                     (4, 41, 'in', 1, 'file', NULL, 201, 11),
                     (5, 51, 'in', 1, 'value', 'y', NULL, 41);
                 INSERT INTO task (id, title, project_id, made_in_run_step_id) VALUES (1, 'a', 1, 11), (2, 'b', 1, 41);
                 INSERT INTO task_comment (id, task_id, text, automation_run_step_id) VALUES (1, 1, 'a', 21), (2, 1, 'b', 51);
                 COMMIT;"#
            ))
            .unwrap();
        let count = |sql: &str| -> i64 { engine.conn().query_row(sql, [], |r| r.get(0)).unwrap() };
        let ids = |sql: &str| -> Vec<i64> {
            let conn = engine.conn();
            let mut stmt = conn.prepare(sql).unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        let feed = count("SELECT COALESCE(MAX(id), 0) FROM change_feed");
        let shape = || -> Vec<String> {
            let conn = engine.conn();
            let mut stmt = conn
                .prepare("SELECT type || ' ' || name || ' ' || IFNULL(sql, '') FROM sqlite_master ORDER BY type, name")
                .unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        let shape_at_147 = shape();

        run(&engine, &dir, steps_through(148), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 148);
        assert_eq!(shape(), shape_at_147, "the indexes made for the step are dropped, so the shape stays v147's");
        let steps = ids("SELECT id FROM automation_run_step ORDER BY id");
        assert_eq!(steps, [41, 51], "only a run still going keeps its steps");
        assert_eq!(ids("SELECT id FROM automation_run_def ORDER BY id"), [40, 50]);
        assert_eq!(ids("SELECT id FROM automation_run_value ORDER BY id"), [4, 5]);
        assert_eq!(ids("SELECT id FROM attachment ORDER BY id"), [202, 203], "the files on the run stay");
        assert_eq!(ids("SELECT owner_id FROM search_doc ORDER BY owner_id"), [202, 203], "the words go with the files");
        assert_eq!(ids("SELECT id FROM automation_run ORDER BY id"), [1, 2, 3, 4, 5]);
        assert_eq!(ids("SELECT id FROM automation_run_task ORDER BY id"), [101, 104], "the rounds stay");
        assert_eq!(ids("SELECT id FROM automation_run_pass"), [1]);

        let cut: (Option<i64>, Option<i64>) = engine
            .conn()
            .query_row("SELECT from_run_step_id, attachment_id FROM automation_run_value WHERE id = 4", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(cut, (None, None), "a file handed on from a step going is cut loose");
        assert_eq!(count("SELECT from_run_step_id FROM automation_run_value WHERE id = 5"), 41);

        assert_eq!(count("SELECT COUNT(*) FROM task WHERE id = 1 AND made_in_run_step_id IS NULL"), 1);
        assert_eq!(count("SELECT made_in_run_step_id FROM task WHERE id = 2"), 41);
        assert_eq!(count("SELECT COUNT(*) FROM task_comment WHERE id = 1 AND automation_run_step_id IS NULL"), 1);
        assert_eq!(count("SELECT automation_run_step_id FROM task_comment WHERE id = 2"), 51);

        let written = |dataset: &str, row: i64, op: &str| -> i64 {
            engine
                .conn()
                .query_row(
                    "SELECT COUNT(*) FROM change_feed WHERE id > ?1 AND dataset = ?2 AND row_id = ?3 AND op = ?4 \
                       AND project IS NULL",
                    rusqlite::params![feed, dataset, row, op],
                    |r| r.get(0),
                )
                .unwrap()
        };
        for (dataset, row, op) in
            [("task", 1, "update"), ("task_comment", 1, "update"), ("attachment", 201, "delete"), ("attachment", 204, "delete")]
        {
            assert_eq!(written(dataset, row, op), 1, "{dataset} {row} {op} is on the change feed, once and with no window");
        }
        for (dataset, row) in [("task", 2), ("task_comment", 2), ("attachment", 202), ("attachment", 203)] {
            assert_eq!(
                count(&format!("SELECT COUNT(*) FROM change_feed WHERE id > {feed} AND dataset = '{dataset}' AND row_id = {row}")),
                0,
                "{dataset} {row} was not rewritten, so it is not on the feed",
            );
        }
        assert_eq!(
            count(&format!("SELECT COUNT(*) FROM change_feed WHERE id > {feed} AND dataset = 'search_doc'")),
            0,
            "a table that is not a record stays off the feed",
        );
        assert_eq!(count("SELECT COUNT(*) FROM pragma_foreign_key_check"), 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v148: a store with no ended run is raised past it with nothing let go of.
    #[test]
    fn a_store_with_no_ended_run_is_raised_past_v148_with_nothing_let_go_of() {
        let dir = scratch("ended-run-lets-go-none");
        let engine = store_at(&dir, 147);
        engine
            .conn()
            .execute_batch(
                "BEGIN;
                 INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'A');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'running');
                 INSERT INTO automation_run_def (id, run_id, name) VALUES (10, 1, '書く');
                 INSERT INTO automation_run_step (id, run_id, run_def_id, seq, status) VALUES (11, 1, 10, 1, 'running');
                 INSERT INTO automation_run_value (id, run_step_id, direction, port_id, kind, value) VALUES (1, 11, 'in', 1, 'value', 'x');
                 COMMIT;",
            )
            .unwrap();

        run(&engine, &dir, steps_through(148), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 148);
        let count = |table: &str| -> i64 {
            engine.conn().query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap()
        };
        assert_eq!(count("automation_run_def"), 1);
        assert_eq!(count("automation_run_step"), 1);
        assert_eq!(count("automation_run_value"), 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v153: a carrier that read its server for leftover rows, or finished deleting them, reads it again
    /// from the beginning, and what the day spent and where the sending stands stay as they are.
    #[test]
    fn a_carrier_left_before_v153_reads_the_server_again_for_leftover_launches() {
        // (strays, strays_read_to, strays_gone_at, keys_kept, reread_waits) as v152 left them
        type Case = (Option<i64>, Option<&'static str>, Option<&'static str>, Option<i64>, Option<i64>);
        type Left = (Option<i64>, Option<String>, Option<String>, Option<i64>, Option<i64>);
        let cases: [Case; 4] = [
            (Some(1), None, Some("2026-11-16T00:00:00Z"), Some(0), Some(0)),
            (Some(0), None, None, None, None),
            (Some(1), Some("40"), None, Some(2000), Some(1)),
            (None, Some("40"), None, None, None),
        ];
        for (at, (strays, read_to, gone_at, kept, waits)) in cases.into_iter().enumerate() {
            let dir = scratch(&format!("viewer-strays-again-{at}"));
            let engine = store_at(&dir, 152);
            engine
                .conn()
                .execute(
                    "INSERT INTO viewer_send (id, version, placed, seq, spent, spent_on, build, strays, \
                     strays_read_to, strays_gone_at, keys_kept, reread_waits)
                     VALUES (1, 12, 12, 41, 300, '2026-11-27', 4, ?1, ?2, ?3, ?4, ?5)",
                    rusqlite::params![strays, read_to, gone_at, kept, waits],
                )
                .unwrap();

            run(&engine, &dir, steps_through(153), &mut crate::progress::ignore).unwrap();

            assert_eq!(engine.format_version().unwrap(), 153);
            let row: Left = engine
                .conn()
                .query_row(
                    "SELECT strays, strays_read_to, strays_gone_at, keys_kept, reread_waits \
                     FROM viewer_send WHERE id = 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .unwrap();
            assert_eq!(row, (None, None, None, None, None), "case {at}: the server is read again");
            let kept: (i64, i64, i64, i64, Option<String>, i64) = engine
                .conn()
                .query_row(
                    "SELECT version, placed, seq, spent, spent_on, build FROM viewer_send WHERE id = 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
                )
                .unwrap();
            assert_eq!(
                kept,
                (12, 12, 41, 300, Some("2026-11-27".into()), 4),
                "case {at}: the sending stands where it was"
            );
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    /// v151: where the carrier was left at v150 reads as "none counted" and "not held back", a deleting
    /// part way through reads again from the beginning, what is written afterwards comes back, and the
    /// holding back takes no word but yes or no.
    #[test]
    fn a_carrier_left_before_v151_has_counted_nothing_and_held_nothing_back() {
        let dir = scratch("viewer-reread");
        let engine = store_at(&dir, 150);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO viewer_send (id, version, placed, seq, spent, build, strays, strays_read_to)
                 VALUES (1, 12, 12, 41, 0, 4, 1, '40');",
            )
            .unwrap();

        run(&engine, &dir, steps_through(151), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 151);
        let read = || -> (Option<String>, Option<i64>, Option<i64>) {
            engine
                .conn()
                .query_row("SELECT strays_read_to, keys_kept, reread_waits FROM viewer_send WHERE id = 1", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .unwrap()
        };
        assert_eq!(
            read(),
            (None, None, None),
            "the row stays, nothing was counted yet, and the deleting part way through starts over"
        );
        engine
            .conn()
            .execute(
                "UPDATE viewer_send SET strays_read_to = '40', keys_kept = 2000, reread_waits = 1 WHERE id = 1",
                [],
            )
            .unwrap();
        assert_eq!(read(), (Some("40".into()), Some(2000), Some(1)));
        assert!(
            engine.conn().execute("UPDATE viewer_send SET reread_waits = 2 WHERE id = 1", []).is_err(),
            "held back or not, and nothing else",
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v149: where the carrier was left at v148 reads as "not read yet" and "not deleted yet", what is
    /// written afterwards comes back, and the finding takes no word but none or some.
    #[test]
    fn a_carrier_left_before_v149_has_not_read_the_server_for_leftover_runs() {
        let dir = scratch("viewer-strays");
        let engine = store_at(&dir, 148);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO viewer_send (id, version, cursor, placed, seq, spent, build)
                 VALUES (1, 12, 900, 12, 41, 0, 3);",
            )
            .unwrap();

        run(&engine, &dir, steps_through(149), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 149);
        let read = || -> (i64, Option<i64>, Option<String>, Option<String>) {
            engine
                .conn()
                .query_row("SELECT cursor, strays, strays_read_to, strays_gone_at FROM viewer_send WHERE id = 1", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })
                .unwrap()
        };
        assert_eq!(read(), (900, None, None, None), "the row stays, and nothing was read or deleted yet");
        engine
            .conn()
            .execute(
                "UPDATE viewer_send SET strays = 1, strays_read_to = '4000', \
                 strays_gone_at = '2026-11-16T00:00:00Z' WHERE id = 1",
                [],
            )
            .unwrap();
        assert_eq!(
            read(),
            (900, Some(1), Some("4000".into()), Some("2026-11-16T00:00:00Z".into()))
        );
        assert!(
            engine.conn().execute("UPDATE viewer_send SET strays = 2 WHERE id = 1", []).is_err(),
            "none or some, and nothing else",
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v150: the carrier's cursor moves to its line among the feed's readers as it stands, and leaves
    /// `viewer_send` with the rest of the row untouched. The line reads as "reading" only where a server
    /// is set up, the switch is not off, and the carrier has read something out.
    #[test]
    fn a_carrier_left_before_v150_becomes_the_feeds_first_reader() {
        // (what the store holds besides the carrier's row, its cursor and version, the line it ends with)
        type Case = (&'static str, i64, i64, Option<(i64, i64)>);
        let cases: [Case; 5] = [
            ("server", 900, 12, Some((900, 1))),
            ("server switch-on", 900, 12, Some((900, 1))),
            ("server switch-off", 900, 12, Some((900, 0))),
            ("", 900, 12, Some((900, 0))),
            ("server", 0, 0, Some((0, 0))),
        ];
        for (at, (holds, cursor, version, line)) in cases.into_iter().enumerate() {
            let dir = scratch(&format!("feed-reader-{at}"));
            let engine = store_at(&dir, 149);
            engine
                .conn()
                .execute(
                    "INSERT INTO viewer_send (id, version, cursor, placed, seq, spent, build)
                     VALUES (1, ?1, ?2, 12, 41, 0, 3)",
                    [version, cursor],
                )
                .unwrap();
            if holds.contains("server") {
                engine
                    .conn()
                    .execute_batch(
                        "INSERT INTO secret (area, field_key, value) VALUES ('viewer', 'worker_url', 'https://example.invalid');
                         INSERT INTO secret (area, field_key, value) VALUES ('viewer', 'auth_token', 'token');",
                    )
                    .unwrap();
            }
            if holds.contains("switch-on") {
                engine.conn().execute_batch("INSERT INTO viewer_switch (id, sending) VALUES (1, 1);").unwrap();
            }
            if holds.contains("switch-off") {
                engine.conn().execute_batch("INSERT INTO viewer_switch (id, sending) VALUES (1, 0);").unwrap();
            }

            run(&engine, &dir, steps_through(150), &mut crate::progress::ignore).unwrap();

            assert_eq!(engine.format_version().unwrap(), 150);
            let found: Option<(i64, i64)> = engine
                .conn()
                .query_row("SELECT cursor, reading FROM feed_reader WHERE name = 'viewer'", [], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()
                .unwrap();
            assert_eq!(found, line, "case {at}: {holds:?} at cursor {cursor}, version {version}");
            let tx = engine.conn().unchecked_transaction().unwrap();
            assert!(
                !column_names(&tx, "viewer_send").unwrap().iter().any(|c| c == "cursor"),
                "the cursor leaves viewer_send"
            );
            drop(tx);
            let rest: (i64, i64, i64, i64) = engine
                .conn()
                .query_row("SELECT version, placed, seq, build FROM viewer_send WHERE id = 1", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })
                .unwrap();
            assert_eq!(rest, (version, 12, 41, 3), "and the rest of the row stays");
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    /// v152: a store born before stores were laid out for incremental vacuum is laid out for it once the
    /// chain has run, and the pages its deletes had freed leave the file in the same `VACUUM`.
    #[test]
    fn a_store_born_before_v152_is_laid_out_for_incremental_vacuum() {
        let dir = scratch("incremental-vacuum");
        let engine = store_at(&dir, 151);
        engine
            .conn()
            .execute_batch(
                "CREATE TABLE ballast (b BLOB);
                 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 200)
                 INSERT INTO ballast SELECT randomblob(4000) FROM n;
                 DROP TABLE ballast;",
            )
            .unwrap();
        let pragma = |name: &str| -> i64 {
            engine.conn().query_row(&format!("PRAGMA {name}"), [], |r| r.get(0)).unwrap()
        };
        assert_eq!(pragma("auto_vacuum"), 0, "born before, the file is not laid out for it");
        assert!(pragma("freelist_count") >= 200, "and the deleted rows' pages stay in it");

        run(&engine, &dir, steps_through(152), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 152);
        assert_eq!(pragma("auto_vacuum"), 2, "laid out for incremental vacuum");
        assert_eq!(pragma("freelist_count"), 0, "the free pages left the file");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v150 on a store whose carrier never wrote a row: there is nothing to move, and no line is written.
    #[test]
    fn a_store_with_no_carrier_row_has_no_reader_after_v150() {
        let dir = scratch("feed-reader-none");
        let engine = store_at(&dir, 149);

        run(&engine, &dir, steps_through(150), &mut crate::progress::ignore).unwrap();

        let lines: i64 = engine.conn().query_row("SELECT COUNT(*) FROM feed_reader", [], |r| r.get(0)).unwrap();
        assert_eq!(lines, 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v76 closes the way out's name: a row still without one is named the way v74 names it, and a row
    /// written without one afterwards is refused by the store itself.
    #[test]
    fn a_way_out_s_name_is_declared_not_null() {
        let dir = scratch("way-out-name-not-null");
        let engine = store_at(&dir, 75);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO automation_exit (id, owner_kind, owner_id, name) VALUES
                     (31, 'step', 11, NULL), (32, 'step', 11, '*'),
                     (33, 'step', 12, NULL), (34, 'step', 12, '完了');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        let name = |id: i64| -> String {
            engine
                .conn()
                .query_row("SELECT name FROM automation_exit WHERE id = ?1", [id], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(name(31), "完了");
        assert_eq!(name(33), "完了 (33)", "its owner already had a 完了");
        let refused = engine.conn().execute(
            "INSERT INTO automation_exit (id, owner_kind, owner_id, name) VALUES (35, 'step', 13, NULL)",
            [],
        );
        assert!(refused.is_err(), "a way out written without a name is refused: {refused:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v154: each step execution names what its copy named — the version, the placement and the step —
    /// and `run_def_id` goes, with its reference. A run not over, a failure nobody has seen and a run that
    /// still keeps a step are given the version of the last copy they took, and the default agent that
    /// copy was read with: the agent of the steps that chose none of their own and fell back to no role's.
    /// A run that is over and keeps no step is given neither. The copies stay.
    #[test]
    fn each_run_points_at_the_version_its_last_copy_was_taken_from_at_v154() {
        let dir = scratch("runs-point-at-versions");
        let engine = store_at(&dir, 153);
        let at = "2026-11-27T00:00:00Z";
        engine
            .conn()
            .execute_batch(&format!(
                r#"BEGIN;
                 INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'A');
                 INSERT INTO automation_version (id, automation_id, version, placements, cfgs, placement_steps, edges, wires, roles)
                     VALUES (1, 1, 2, '[]', '[]', '[{{"placement_id":7,"step_id":70,"agent":"codex"}}]', '[]', '[]',
                             '[{{"id":1,"agent":"claude-code"}}]');
                 INSERT INTO automation_run (id, automation_id, project_id, status, acknowledged_at) VALUES
                     (1, 1, 1, 'running', NULL), (2, 1, 1, 'paused', NULL), (3, 1, 1, 'failed', NULL),
                     (4, 1, 1, 'failed', '{at}'), (5, 1, 1, 'completed', NULL), (6, 1, 1, 'completed', NULL),
                     (7, 1, 1, 'running', NULL);
                 INSERT INTO automation_run_def (id, run_id, placement_id, step_id, automation_version, name, agent) VALUES
                     (10, 1, 7, 70, 2, '選ぶ', 'codex'), (11, 1, 8, 80, 2, '書く', 'gemini'),
                     (12, 1, 9, 90, 2, '見る', 'claude-code'), (13, 1, 6, 60, 2, '取る', ''),
                     (20, 2, 9, 90, 2, '見る', 'claude-code'),
                     (30, 3, 7, 70, 2, '選ぶ', 'codex'),
                     (40, 4, 8, 80, 2, '書く', 'gemini'),
                     (50, 5, 8, 80, 2, '書く', 'gemini'),
                     (71, 7, 8, 80, 1, '書く', 'gemini'), (72, 7, 8, 80, 2, '書く', 'gemini');
                 INSERT INTO automation_run_step (id, run_id, run_def_id, seq, status) VALUES
                     (14, 1, 10, 1, 'done'), (15, 1, 11, 2, 'running'), (51, 5, 50, 1, 'done'), (73, 7, 71, 1, 'done');
                 COMMIT;"#
            ))
            .unwrap();
        let copies_before: i64 =
            engine.conn().query_row("SELECT COUNT(*) FROM automation_run_def", [], |r| r.get(0)).unwrap();

        run(&engine, &dir, steps_through(154), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 154);
        let columns = |table: &str| -> Vec<String> {
            let conn = engine.conn();
            let mut stmt = conn.prepare("SELECT name FROM pragma_table_info(?1)").unwrap();
            stmt.query_map([table], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        let steps = columns("automation_run_step");
        assert!(!steps.iter().any(|c| c == "run_def_id"), "{steps:?}");
        for column in ["automation_version", "placement_id", "step_id"] {
            assert!(steps.iter().any(|c| c == column), "{column} in {steps:?}");
        }
        let runs = columns("automation_run");
        assert!(runs.iter().any(|c| c == "automation_version") && runs.iter().any(|c| c == "default_agent"), "{runs:?}");
        let references: i64 = engine
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM pragma_foreign_key_list('automation_run_step') WHERE \"table\" = 'automation_run_def'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(references, 0, "nothing holds a copy any more");

        let key = |id: i64| -> (Option<i64>, Option<i64>, Option<i64>) {
            engine
                .conn()
                .query_row(
                    "SELECT automation_version, placement_id, step_id FROM automation_run_step WHERE id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap()
        };
        assert_eq!(key(14), (Some(2), Some(7), Some(70)));
        assert_eq!(key(15), (Some(2), Some(8), Some(80)));
        assert_eq!(key(51), (Some(2), Some(8), Some(80)));
        assert_eq!(key(73), (Some(1), Some(8), Some(80)), "a step names the copy it ran, not the run's last");

        let pointed = |id: i64| -> (Option<i64>, Option<String>) {
            engine
                .conn()
                .query_row("SELECT automation_version, default_agent FROM automation_run WHERE id = ?1", [id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .unwrap()
        };
        assert_eq!(pointed(1), (Some(2), Some("gemini".into())), "the agent a step fell back to that is no role's");
        assert_eq!(pointed(2), (Some(2), Some("claude-code".into())), "a role's, where every step fell back to one");
        assert_eq!(pointed(3), (Some(2), None), "every step chose its own: nothing reads the default");
        assert_eq!(pointed(4), (None, None), "a failure somebody has seen, keeping no step");
        assert_eq!(pointed(5), (Some(2), Some("gemini".into())), "a run that is over but still keeps a step");
        assert_eq!(pointed(6), (None, None), "a run that is over and took no copy");
        assert_eq!(pointed(7), (Some(2), Some("gemini".into())), "the version of the last copy it took");

        let copies_after: i64 =
            engine.conn().query_row("SELECT COUNT(*) FROM automation_run_def", [], |r| r.get(0)).unwrap();
        assert_eq!(copies_after, copies_before, "the copies stay");
        let broken = {
            let conn = engine.conn();
            let mut check = conn.prepare("PRAGMA foreign_key_check").unwrap();
            let rows = check.query_map([], |_| Ok(())).unwrap();
            rows.count()
        };
        assert_eq!(broken, 0, "no row names one that is not there");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v155: a step written before it is outside a clean room, the column takes the switch afterwards
    /// and refuses anything but 0 and 1, and a run's old copies are not given it.
    #[test]
    fn a_step_written_before_v155_is_outside_a_clean_room() {
        let dir = scratch("step-clean-room");
        let engine = store_at(&dir, 154);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation_action (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_action_step (id, action_id, name) VALUES (1, 1, 'write');",
            )
            .unwrap();

        run(&engine, &dir, steps_through(165), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 165);
        let clean_room = || -> bool {
            engine
                .conn()
                .query_row("SELECT clean_room FROM automation_action_step WHERE id = 1", [], |r| r.get(0))
                .unwrap()
        };
        assert!(!clean_room(), "no step ran in a clean room before");
        engine.conn().execute("UPDATE automation_action_step SET clean_room = 1 WHERE id = 1", []).unwrap();
        assert!(clean_room());
        let refused = engine.conn().execute("UPDATE automation_action_step SET clean_room = 2 WHERE id = 1", []);
        assert!(refused.is_err(), "the switch is on or off: {refused:?}");
        let on_copies: i64 = engine
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('automation_run_def') WHERE name = 'clean_room'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(on_copies, 0, "nothing reads a run's old copies");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v156: a step written before it is handed no file, a version saved before it holds `[]`, a file
    /// output says nothing of where its file goes, and a run's old copies are not given any of it.
    #[test]
    fn a_step_written_before_v156_reads_no_file() {
        let dir = scratch("step-files");
        let engine = store_at(&dir, 155);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation_action (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_action_step (id, action_id, name) VALUES (1, 1, 'write');
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name) VALUES (1, 'step', 1, '完了');
                 INSERT INTO automation_port (id, owner_kind, owner_id, direction, name, kind)
                     VALUES (1, 'exit', 1, 'out', '計画', 'file');
                 INSERT INTO automation_action_version
                     (id, action_id, version, steps, exits, ports, cfgs, edges, wires)
                     VALUES (1, 1, 1, '[]', '[]', '[]', '[]', '[]', '[]');",
            )
            .unwrap();

        run(&engine, &dir, steps_through(165), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 165);
        let count = |sql: &str| -> i64 { engine.conn().query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(count("SELECT COUNT(*) FROM automation_step_file"), 0, "no step was handed a file");
        let files: String =
            engine.conn().query_row("SELECT files FROM automation_action_version WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(files, "[]", "a version saved before holds none");
        let (place_at, ext): (Option<String>, Option<String>) = engine
            .conn()
            .query_row("SELECT place_at, ext FROM automation_port WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!((place_at, ext), (None, None), "no output said where its file goes");
        engine
            .conn()
            .execute_batch(
                "INSERT INTO automation_step_file (id, step_id, name, path) VALUES (1, 1, '仕様', 'spec.md');",
            )
            .unwrap();
        let on_copies = count(
            "SELECT COUNT(*) FROM pragma_table_info('automation_run_def') WHERE name IN ('files', 'place_at', 'ext')",
        );
        assert_eq!(on_copies, 0, "nothing reads a run's old copies");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v157: a step written before it had nothing put down, and a step can keep what it had.
    #[test]
    fn a_step_written_before_v157_had_nothing_placed() {
        let dir = scratch("run-step-placed");
        let engine = store_at(&dir, 156);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'running');
                 INSERT INTO automation_run_step (id, run_id, seq, status) VALUES (1, 1, 1, 'running');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let placed = |engine: &StoreEngine| -> String {
            engine.conn().query_row("SELECT placed FROM automation_run_step WHERE id = 1", [], |r| r.get(0)).unwrap()
        };
        assert_eq!(placed(&engine), "", "a step from before had nothing put down");
        engine
            .conn()
            .execute("UPDATE automation_run_step SET placed = '[{\"name\":\"仕様\",\"placed_as\":\"k7f2q9.md\"}]' WHERE id = 1", [])
            .unwrap();
        assert!(placed(&engine).contains("k7f2q9.md"));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v158: a step written before it had no room, and a step can keep where its room is.
    #[test]
    fn a_step_written_before_v158_had_no_room() {
        let dir = scratch("run-step-room");
        let engine = store_at(&dir, 157);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'running');
                 INSERT INTO automation_run_step (id, run_id, seq, status) VALUES (1, 1, 1, 'running');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let room = |engine: &StoreEngine| -> String {
            engine.conn().query_row("SELECT room FROM automation_run_step WHERE id = 1", [], |r| r.get(0)).unwrap()
        };
        assert_eq!(room(&engine), "", "a step from before had no room");
        engine
            .conn()
            .execute("UPDATE automation_run_step SET room = '/tmp/amenbo-room-0123456789abcdef' WHERE id = 1", [])
            .unwrap();
        assert!(room(&engine).ends_with("amenbo-room-0123456789abcdef"));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v159: a step written before it is handed no MCP server, a version saved before it holds `[]`, and
    /// a run's old copies are not given any of it.
    #[test]
    fn a_step_written_before_v159_is_handed_no_mcp_server() {
        let dir = scratch("step-mcp");
        let engine = store_at(&dir, 158);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation_action (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_action_step (id, action_id, name, clean_room) VALUES (1, 1, 'check', 1);
                 INSERT INTO automation_action_version
                     (id, action_id, version, steps, exits, ports, cfgs, edges, wires, files)
                     VALUES (1, 1, 1, '[]', '[]', '[]', '[]', '[]', '[]', '[]');",
            )
            .unwrap();

        run(&engine, &dir, steps_through(165), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 165);
        let count = |sql: &str| -> i64 { engine.conn().query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(count("SELECT COUNT(*) FROM automation_step_mcp"), 0, "no step was handed a server");
        let mcp: String =
            engine.conn().query_row("SELECT mcp FROM automation_action_version WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(mcp, "[]", "a version saved before holds none");
        engine
            .conn()
            .execute_batch(
                "INSERT INTO automation_step_mcp (id, step_id, name, command, args, tools)
                     VALUES (1, 1, 'lint', 'lint-mcp', '[]', '[\"check\"]');",
            )
            .unwrap();
        let on_copies = count("SELECT COUNT(*) FROM pragma_table_info('automation_run_def') WHERE name = 'mcp'");
        assert_eq!(on_copies, 0, "nothing reads a run's old copies");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v160: every error way out, on the rows and in each saved version, is given the three outputs Amenbo
    /// fills — the version under the rows' own ids where the way out is still there, and under new ones
    /// past every id issued where it is gone — and a person's output under one of their names is renamed.
    #[test]
    fn every_error_way_out_from_before_v160_carries_what_amenbo_fills() {
        let dir = scratch("failure-outputs");
        let engine = store_at(&dir, 159);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation_action (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_action_step (id, action_id, name) VALUES (1, 1, 'write');
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name, order_key) VALUES (1, 'step', 1, '完了', 'a');
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name, order_key) VALUES (2, 'step', 1, '*', 'b');
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name, order_key) VALUES (3, 'action', 1, '*', 'a');
                 INSERT INTO automation_port (id, owner_kind, owner_id, direction, name, kind, order_key)
                     VALUES (7, 'exit', 2, 'out', '理由', 'value', 'a');
                 INSERT INTO automation_action_version
                     (id, action_id, version, steps, exits, ports, cfgs, edges, wires, files, mcp)
                     VALUES (1, 1, 1, '[]',
                         '[{\"id\":3,\"name\":\"*\"},{\"id\":1,\"name\":\"完了\"},{\"id\":2,\"name\":\"*\"},{\"id\":9,\"name\":\"*\"}]',
                         '[{\"id\":7,\"owner_kind\":\"exit\",\"owner_id\":2,\"direction\":\"out\",\"name\":\"理由\",\"order_key\":\"a\"}]',
                         '[]', '[]', '[]', '[]', '[]');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let conn = engine.conn();
        let outs = |exit: i64| -> Vec<(i64, String, Option<String>, bool)> {
            let mut stmt = conn
                .prepare(
                    "SELECT id, name, fills, required FROM automation_port \
                     WHERE owner_kind = 'exit' AND owner_id = ?1 ORDER BY order_key, id",
                )
                .unwrap();
            let mut rows = Vec::new();
            for row in stmt.query_map([exit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap() {
                rows.push(row.unwrap());
            }
            rows
        };
        let named = |rows: &[(i64, String, Option<String>, bool)]| -> Vec<(String, Option<String>)> {
            rows.iter().map(|(_, name, fills, _)| (name.clone(), fills.clone())).collect()
        };
        let three = |before: &[(&str, Option<&str>)]| -> Vec<(String, Option<String>)> {
            before
                .iter()
                .copied()
                .chain([("種類", Some("kind")), ("理由", Some("reason")), ("時刻", Some("time"))])
                .map(|(n, f)| (n.to_string(), f.map(str::to_string)))
                .collect()
        };
        let on_step = outs(2);
        assert_eq!(named(&on_step), three(&[("理由（利用者）", None)]), "the person's output is renamed, its id kept");
        assert_eq!(on_step[0].0, 7);
        assert!(on_step.iter().all(|(_, _, _, required)| !required), "none of them is required");
        assert_eq!(named(&outs(3)), three(&[]), "the action's error way out too");
        assert!(outs(1).is_empty(), "no other way out is given them");

        let ports: String = conn.query_row("SELECT ports FROM automation_action_version WHERE id = 1", [], |r| r.get(0)).unwrap();
        let ports: Vec<serde_json::Value> = serde_json::from_str(&ports).unwrap();
        let held = |exit: i64| -> Vec<serde_json::Value> {
            ports.iter().filter(|p| p["owner_id"].as_i64() == Some(exit)).cloned().collect()
        };
        let ids = |rows: &[serde_json::Value]| -> Vec<i64> { rows.iter().map(|p| p["id"].as_i64().unwrap()).collect() };
        let owners: Vec<i64> = ports.iter().map(|p| p["owner_id"].as_i64().unwrap()).collect();
        assert_eq!(owners, [3, 3, 3, 2, 2, 2, 2, 9, 9, 9], "in the order of the version's ways out");
        assert_eq!(ids(&held(2)), on_step.iter().map(|r| r.0).collect::<Vec<_>>(), "the rows' own ids");
        assert_eq!(held(2)[0]["name"], "理由（利用者）");
        assert_eq!(ids(&held(3)), outs(3).iter().map(|r| r.0).collect::<Vec<_>>());
        let gone = ids(&held(9));
        let live_max: i64 = conn.query_row("SELECT MAX(id) FROM automation_port", [], |r| r.get(0)).unwrap();
        assert!(gone.iter().all(|id| *id > live_max), "a way out that is gone is given new ids: {gone:?}");
        let issued: i64 =
            conn.query_row("SELECT seq FROM sqlite_sequence WHERE name = 'automation_port'", [], |r| r.get(0)).unwrap();
        assert!(gone.iter().all(|id| *id <= issued), "and they are never issued again");
        let on_gone = held(9);
        let fills: Vec<&str> = on_gone.iter().map(|p| p["fills"].as_str().unwrap()).collect();
        assert_eq!(fills, ["kind", "reason", "time"]);

        let refused = conn.execute("UPDATE automation_port SET fills = 'when' WHERE id = 7", []);
        assert!(refused.is_err(), "fills is one of the three: {refused:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v161: the built-in that splits by an axis is renamed on its action, its step, the step in each
    /// saved version and a run's copy of it — and nothing else moves: a person's action under the old
    /// name, the ways out, the version and every `updated_at` stay as they were.
    #[test]
    fn the_split_by_an_axis_is_renamed_at_v161() {
        let dir = scratch("split-by-dim-renamed");
        let engine = store_at(&dir, 160);
        let at = "2026-12-01T00:00:00Z";
        let steps = |id: i64, action: i64| {
            format!(r#"[{{"id":{id},"action_id":{action},"name":"分類で分ける","builtin":"split_by_dim"}}]"#)
        };
        engine
            .conn()
            .execute_batch(&format!(
                r#"BEGIN;
                 INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation_action
                     (id, project_id, name, entry_step_id, builtin, builtin_version, order_key, created_at, updated_at)
                 VALUES (1, 1, '分類で分ける', 1, 'split_by_dim', 1, 'm', '{at}', '{at}'),
                        (2, 1, '分類で分ける', 2, NULL, NULL, 'n', '{at}', '{at}');
                 INSERT INTO automation_action_step (id, action_id, name, builtin, created_at, updated_at)
                 VALUES (1, 1, '分類で分ける', 'split_by_dim', '{at}', '{at}'), (2, 2, '分類で分ける', NULL, '{at}', '{at}');
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name, order_key)
                 VALUES (1, 'action', 1, '分類なし', 'm'), (2, 'step', 1, '分類なし', 'm');
                 INSERT INTO automation_action_version
                     (id, action_id, version, steps, exits, ports, cfgs, edges, wires, files, mcp, created_at, updated_at)
                     VALUES (1, 1, 1, '{s1}', '[]', '[]', '[]', '[]', '[]', '[]', '[]', '{at}', '{at}'),
                            (2, 2, 1, '{s2}', '[]', '[]', '[]', '[]', '[]', '[]', '[]', '{at}', '{at}');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'A');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'completed');
                 INSERT INTO automation_run_def (id, run_id, placement_id, step_id, name, builtin, agent) VALUES
                     (1, 1, 1, 1, '分類で分ける', 'split_by_dim', ''), (2, 1, 2, 2, '分類で分ける', NULL, '');
                 COMMIT;"#,
                s1 = steps(1, 1),
                s2 = steps(2, 2).replace(r#""split_by_dim""#, "null"),
            ))
            .unwrap();

        run(&engine, &dir, steps_through(165), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 165);
        let conn = engine.conn();
        let names = |sql: &str| -> Vec<String> {
            let mut stmt = conn.prepare(sql).unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        let renamed = ["分類で分岐する", "分類で分ける"];
        assert_eq!(names("SELECT name FROM automation_action ORDER BY id"), renamed, "a person's action keeps its name");
        assert_eq!(names("SELECT name FROM automation_action_step ORDER BY id"), renamed);
        assert_eq!(names("SELECT name FROM automation_run_def ORDER BY id"), renamed, "a run's copy too");
        let saved: Vec<String> = names("SELECT steps FROM automation_action_version ORDER BY id")
            .iter()
            .map(|steps| {
                let steps: Vec<serde_json::Value> = serde_json::from_str(steps).unwrap();
                steps[0]["name"].as_str().unwrap().to_string()
            })
            .collect();
        assert_eq!(saved, renamed, "the step in each saved version too");
        assert_eq!(names("SELECT name FROM automation_exit ORDER BY id"), ["分類なし", "分類なし"], "the ways out stay");
        assert_eq!(names("SELECT builtin FROM automation_action WHERE id = 1"), ["split_by_dim"]);
        let version: i64 =
            conn.query_row("SELECT builtin_version FROM automation_action WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(version, 1, "the action keeps the version its placements stand on");
        for table in ["automation_action", "automation_action_step", "automation_action_version"] {
            let moved: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table} WHERE updated_at <> ?1"), [at], |r| r.get(0))
                .unwrap();
            assert_eq!(moved, 0, "no updated_at is moved in {table}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v162: a port and a file written before it say nothing of where they go in a clean room, and
    /// either can say it after.
    #[test]
    fn a_port_and_a_file_written_before_v162_say_nothing_of_the_room() {
        let dir = scratch("room-path");
        let engine = store_at(&dir, 161);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation_action (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_action_step (id, action_id, name, clean_room) VALUES (1, 1, 'write', 1);
                 INSERT INTO automation_port (id, owner_kind, owner_id, direction, name, kind)
                     VALUES (1, 'step', 1, 'in', '楽譜', 'file');
                 INSERT INTO automation_step_file (id, step_id, name, path) VALUES (1, 1, '仕様', 'spec.md');",
            )
            .unwrap();

        // Stop at v162: v163 gives each of them a path.
        run(&engine, &dir, steps_through(162), &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), 162);
        let room_path = |sql: &str| -> Option<String> { engine.conn().query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(room_path("SELECT room_path FROM automation_port WHERE id = 1"), None);
        assert_eq!(room_path("SELECT room_path FROM automation_step_file WHERE id = 1"), None);
        engine
            .conn()
            .execute_batch(
                "UPDATE automation_port SET room_path = 'src/score.abc' WHERE id = 1;
                 UPDATE automation_step_file SET room_path = 'spec.md' WHERE id = 1;",
            )
            .unwrap();
        assert_eq!(room_path("SELECT room_path FROM automation_port WHERE id = 1").as_deref(), Some("src/score.abc"));
        assert_eq!(room_path("SELECT room_path FROM automation_step_file WHERE id = 1").as_deref(), Some("spec.md"));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v163: each file of a clean-room step already there is given a path in the room — an input from its
    /// name and `.md` for a value, an output from its name and the extension its file is named with, a
    /// file handed to read from its path in the working folder — and no two overlap. A path already said
    /// is kept, and a step outside a clean room, a value output and the error way out's outputs are given
    /// none. Each saved version is given the same paths where it holds the step in a clean room.
    #[test]
    fn each_file_of_a_clean_room_step_is_given_a_path_in_the_room_by_v163() {
        let dir = scratch("room-path-filled");
        let engine = store_at(&dir, 162);
        let at = "2026-01-01T00:00:00Z";
        engine
            .conn()
            .execute_batch(&format!(
                "BEGIN;
                 INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation_action (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_action_step (id, action_id, name, clean_room, order_key)
                     VALUES (1, 1, 'write', 1, 'a'), (2, 1, 'check', 0, 'b');
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name, order_key)
                     VALUES (1, 'step', 1, '完了', 'a'), (2, 'step', 1, '*', 'b'), (3, 'step', 2, '完了', 'a');
                 INSERT INTO automation_port
                     (id, owner_kind, owner_id, direction, name, kind, order_key, ext, place_at, fills, room_path)
                 VALUES (1, 'step', 1, 'in', '前の稿', 'value', 'a', NULL, NULL, NULL, NULL),
                        (2, 'step', 1, 'in', '楽譜', 'file', 'b', NULL, NULL, NULL, NULL),
                        (3, 'step', 1, 'in', 'a/b', 'value', 'c', NULL, NULL, NULL, NULL),
                        (4, 'step', 1, 'in', 'docs', 'file', 'd', NULL, NULL, NULL, NULL),
                        (5, 'step', 1, 'in', '取る', 'task_take', 'e', NULL, NULL, NULL, NULL),
                        (6, 'exit', 1, 'out', '計画', 'file', 'a', '.txt', NULL, NULL, NULL),
                        (7, 'exit', 1, 'out', '図', 'file', 'b', NULL, 'img/fig.png', NULL, NULL),
                        (8, 'exit', 1, 'out', '結果', 'value', 'c', NULL, NULL, NULL, NULL),
                        (9, 'exit', 1, 'out', '既に', 'file', 'd', NULL, NULL, NULL, '楽譜'),
                        (10, 'exit', 1, 'out', '下書き', 'file', 'e', NULL, NULL, NULL, NULL),
                        (11, 'exit', 2, 'out', '経緯', 'file', 'a', NULL, NULL, NULL, NULL),
                        (12, 'exit', 2, 'out', '種類', 'value', 'b', NULL, NULL, 'kind', NULL),
                        (13, 'step', 2, 'in', 'x', 'value', 'a', NULL, NULL, NULL, NULL),
                        (14, 'step', 1, 'in', '先', 'value', '0', NULL, NULL, NULL, NULL),
                        (15, 'step', 1, 'in', 'ノート', 'value', 'f', NULL, NULL, NULL, NULL),
                        (16, 'exit', 1, 'out', 'ノート', 'file', 'f', '.md', NULL, NULL, NULL);
                 INSERT INTO automation_step_file (id, step_id, name, path, order_key)
                     VALUES (1, 1, '仕様', 'docs/spec.md', 'a'), (2, 1, 'メモ', './前の稿.md', 'b'), (3, 2, 'y', 'y.md', 'a');
                 INSERT INTO automation_action_version
                     (id, action_id, version, steps, exits, ports, cfgs, edges, wires, files, mcp, created_at, updated_at)
                 SELECT v, 1, v,
                     (SELECT json_group_array(CASE WHEN clean_room AND v = 1
                          THEN json_object('id', id, 'action_id', action_id, 'name', name, 'clean_room', json('true'))
                          ELSE json_object('id', id, 'action_id', action_id, 'name', name) END)
                      FROM automation_action_step),
                     (SELECT json_group_array(json_object('id', id, 'owner_kind', owner_kind, 'owner_id', owner_id,
                          'name', name, 'order_key', order_key)) FROM (SELECT * FROM automation_exit ORDER BY id DESC)),
                     (SELECT json_group_array(json_patch(
                          json_object('id', id, 'owner_kind', owner_kind, 'owner_id', owner_id, 'direction', direction,
                              'name', name, 'kind', kind, 'order_key', order_key),
                          json_object('ext', ext, 'place_at', place_at, 'fills', fills, 'room_path', room_path)))
                      FROM (SELECT * FROM automation_port ORDER BY id DESC)),
                     '[]', '[]', '[]',
                     (SELECT json_group_array(json_object('id', id, 'step_id', step_id, 'name', name, 'path', path,
                          'order_key', order_key)) FROM automation_step_file),
                     '[]', '{at}', '{at}'
                 FROM (SELECT 1 AS v UNION ALL SELECT 2);
                 COMMIT;"
            ))
            .unwrap();
        let outside: String =
            engine.conn().query_row("SELECT ports FROM automation_action_version WHERE id = 2", [], |r| r.get(0)).unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let conn = engine.conn();
        let live = |table: &str| -> BTreeMap<i64, Option<String>> {
            let mut stmt = conn.prepare(&format!("SELECT id, room_path FROM {table}")).unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect()
        };
        let path = |p: &str| Some(p.to_string());
        let ports = live("automation_port");
        let want: BTreeMap<i64, Option<String>> = BTreeMap::from([
            (1, path("前の稿-2.md")),
            (2, path("楽譜-2")),
            (3, path("a_b.md")),
            (4, path("docs-2")),
            (5, None),
            (6, path("計画.txt")),
            (7, path("図.png")),
            (8, None),
            (9, path("楽譜")),
            (10, path("下書き.md")),
            (11, None),
            (12, None),
            (13, None),
            (14, path("先.md")),
            (15, path("ノート.md")),
            (16, path("ノート-2.md")),
        ]);
        assert_eq!(ports, want);
        let files = live("automation_step_file");
        assert_eq!(files, BTreeMap::from([(1, path("docs/spec.md")), (2, path("前の稿.md")), (3, None)]));

        let saved = |column: &str, id: i64| -> BTreeMap<i64, Option<String>> {
            let json: String = conn
                .query_row(&format!("SELECT {column} FROM automation_action_version WHERE id = ?1"), [id], |r| r.get(0))
                .unwrap();
            let rows: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
            rows.iter().map(|r| (r["id"].as_i64().unwrap(), r["room_path"].as_str().map(str::to_string))).collect()
        };
        assert_eq!(saved("ports", 1), ports, "the version holding the step in a clean room is given the same paths");
        assert_eq!(saved("files", 1), files);
        let ports_after: String =
            conn.query_row("SELECT ports FROM automation_action_version WHERE id = 2", [], |r| r.get(0)).unwrap();
        assert_eq!(ports_after, outside, "a version holding the step outside a clean room is left as it was");

        for table in ["automation_port", "automation_step_file"] {
            let moved: i64 =
                conn.query_row(&format!("SELECT COUNT(*) FROM {table} WHERE updated_at <> ''"), [], |r| r.get(0)).unwrap();
            assert_eq!(moved, 0, "no updated_at is moved in {table}");
        }
        let moved: i64 = conn
            .query_row("SELECT COUNT(*) FROM automation_action_version WHERE updated_at <> ?1", [at], |r| r.get(0))
            .unwrap();
        assert_eq!(moved, 0, "no updated_at is moved on a version");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v163 numbers a path in the way before its extension, and its first folder where a folder of the
    /// path is another's file; upper and lower case are the same path.
    #[test]
    fn v163_numbers_a_path_in_the_way() {
        let file = |name: &str, room: V163Room, path: Option<&str>| V163File {
            name: name.to_string(),
            room,
            path: path.map(str::to_string),
        };
        let files = [
            file("src", V163Room::FileIn, Some("SRC")),
            file("楽譜", V163Room::Read("src/score.abc".into()), None),
            file("readme", V163Room::Value, None),
            file("説明", V163Room::Read("README.md".into()), None),
            file(".env", V163Room::FileIn, None),
            file("設定", V163Room::Read(".env".into()), None),
            file("..", V163Room::FileIn, None),
        ];
        let refs: Vec<&V163File> = files.iter().collect();
        let given = v163_paths(&refs);
        let want = [None, Some("src-2/score.abc"), Some("readme-2.md"), Some("README.md"), Some(".env-2"), Some(".env"), Some("_")];
        assert_eq!(given, want.map(|p| p.map(str::to_string)));
    }

    /// v164: a file to read loses whether it was optional and keeps the rest, and a saved version that
    /// still says `"optional"` on a file is left as it was and still reads.
    #[test]
    fn v164_drops_whether_a_file_to_read_is_optional() {
        let dir = scratch("step-file-optional");
        let engine = store_at(&dir, 163);
        let saved = r#"[{"id":1,"step_id":1,"name":"仕様","path":"spec.md","optional":true,"room_path":"spec.md","order_key":"a0","created_at":"2026-12-01T00:00:00Z","updated_at":"2026-12-01T00:00:00Z"}]"#;
        engine
            .conn()
            .execute_batch(&format!(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation_action (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_action_step (id, action_id, name, clean_room) VALUES (1, 1, 'write', 1);
                 INSERT INTO automation_step_file (id, step_id, name, path, optional, room_path, order_key)
                     VALUES (1, 1, '仕様', 'spec.md', 1, 'spec.md', 'a0');
                 INSERT INTO automation_action_version
                     (id, action_id, version, steps, exits, ports, cfgs, edges, wires, files, mcp)
                     VALUES (1, 1, 1, '[]', '[]', '[]', '[]', '[]', '[]', '{saved}', '[]');"
            ))
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let left: i64 = engine
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('automation_step_file') WHERE name = 'optional'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(left, 0, "the column is gone");
        let kept: (String, String, Option<String>) = engine
            .conn()
            .query_row("SELECT name, path, room_path FROM automation_step_file WHERE id = 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert_eq!(kept, ("仕様".into(), "spec.md".into(), Some("spec.md".into())), "the row stays");
        let files: String =
            engine.conn().query_row("SELECT files FROM automation_action_version WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(files, saved, "a saved version is not rewritten");
        let read: Vec<crate::model::AutomationStepFile> = serde_json::from_str(&files).expect("still reads");
        assert_eq!((read[0].name.as_str(), read[0].path.as_str()), ("仕様", "spec.md"));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v165: a port written before rewrites nothing, and one written after can name an input or a file
    /// of its step — and nothing else.
    #[test]
    fn a_port_written_before_v165_rewrites_nothing() {
        let dir = scratch("port-rewrites");
        let engine = store_at(&dir, 164);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation_action (id, project_id, name) VALUES (1, 1, 'work');
                 INSERT INTO automation_action_step (id, action_id, name, clean_room) VALUES (1, 1, 'write', 1);
                 INSERT INTO automation_exit (id, owner_kind, owner_id, name) VALUES (1, 'step', 1, '完了');
                 INSERT INTO automation_port (id, owner_kind, owner_id, direction, name, kind, room_path)
                     VALUES (1, 'exit', 1, 'out', '清書', 'file', 'out/clean.abc');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let rewrites = || -> (Option<String>, Option<i64>, Option<String>) {
            engine
                .conn()
                .query_row("SELECT rewrites_kind, rewrites_id, room_path FROM automation_port WHERE id = 1", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .unwrap()
        };
        assert_eq!(rewrites(), (None, None, Some("out/clean.abc".into())), "the row rewrites nothing");
        engine
            .conn()
            .execute_batch(
                "UPDATE automation_port SET rewrites_kind = 'file', rewrites_id = 3, room_path = NULL WHERE id = 1;",
            )
            .unwrap();
        assert_eq!(rewrites(), (Some("file".into()), Some(3), None));
        let refused = engine.conn().execute("UPDATE automation_port SET rewrites_kind = 'value' WHERE id = 1", []);
        assert!(refused.is_err(), "a value is never rewritten: {refused:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// v166: the copies of a run's steps go, the table and its index with them, and so do the feed's rows
    /// naming them. The run and the feed's other rows stay.
    #[test]
    fn the_copies_of_a_runs_steps_are_dropped_at_v166() {
        let dir = scratch("run-def-dropped");
        let engine = store_at(&dir, 165);
        engine
            .conn()
            .execute_batch(
                "INSERT INTO project (id, name) VALUES (1, 'A');
                 INSERT INTO automation (id, project_id, name) VALUES (1, 1, 'A');
                 INSERT INTO automation_run (id, automation_id, project_id, status) VALUES (1, 1, 1, 'completed');
                 INSERT INTO automation_run_def (id, run_id, name, agent) VALUES (10, 1, '書く', 'claude');
                 INSERT INTO change_feed (id, dataset, row_id, op) VALUES
                     (1, 'automation_run_def', 9, 'delete'), (2, 'automation_run', 1, 'update');",
            )
            .unwrap();

        run(&engine, &dir, STEPS, &mut crate::progress::ignore).unwrap();

        assert_eq!(engine.format_version().unwrap(), LATEST_VERSION);
        let held = |kind: &str, name: &str| -> i64 {
            engine
                .conn()
                .query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = ?1 AND name = ?2", [kind, name], |r| {
                    r.get(0)
                })
                .unwrap()
        };
        assert_eq!(held("table", "automation_run_def"), 0, "the table is gone");
        assert_eq!(held("index", "automation_run_def_by_run"), 0, "and its index with it");
        let datasets: Vec<String> = {
            let conn = engine.conn();
            let mut stmt = conn.prepare("SELECT dataset FROM change_feed ORDER BY id").unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        assert_eq!(datasets, ["automation_run"], "the feed keeps what still has a table");
        let runs: i64 = engine.conn().query_row("SELECT COUNT(*) FROM automation_run", [], |r| r.get(0)).unwrap();
        assert_eq!(runs, 1, "the run stays");
        std::fs::remove_dir_all(&dir).ok();
    }
}
