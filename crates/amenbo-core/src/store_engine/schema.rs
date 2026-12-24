//! SQLite truth-source schema for the engine.
//!
//! The read model is plain indexed SQLite: one table per record type, mirroring the production
//! [`crate::model`] shapes. Each field write UPSERTs its column directly into the read-model table —
//! the store is one local database, so SQLite's write serialisation is the total order and the
//! last write to a field simply wins.
//!
//! The dataset registry below is the single source of truth: the CREATE TABLE DDL and the
//! per-column write whitelist are both derived from it, so they cannot drift. A record may be
//! created field-by-field, so every `NOT NULL` column carries a `DEFAULT` — an `INSERT` of the `id`
//! alone succeeds before the rest of the fields land. `id` is the row key and is the only column not
//! writable through a field write.
//!
//! A column declares what it *is*, not merely how SQLite stores it: its type carries a `CHECK` that
//! says which values the column admits, and a `REFERENCES` that says which rows a reference may name.
//! Every record table's `id` is an `INTEGER PRIMARY KEY` (SQLite's rowid alias — the B-tree key
//! itself, not a TEXT index with a rowid indirection), and every reference column (`fk!`/`fk_opt!`)
//! is `BIGINT … REFERENCES`. The conversational number *is* the key — a task's id is the number it is
//! called by, a decision's id is what renders as `D-<id>` — so there is no separate `number` column,
//! and the same key crosses the boundary (an `i64` in Rust, a `number` in TS), so nothing renders a
//! key as text on the way through. The constructors are `col!` (plain text/integer), `ts!`/`ts_opt!`
//! (RFC3339Z instant), `ts_opt_apart!` (an instant beside a day it excludes), `date_opt!` (`%Y-%m-%d`
//! day), `enum_col!`/`enum_opt!` (closed value set), `bool_col!`, `hash_opt!` (blake3 hex) and
//! `fk!`/`fk_opt!` (foreign key) — declared below in this module.
//!
//! The **spelling** of an integer type says what the column is, not how SQLite stores it: `INTEGER` and
//! `BIGINT` carry the same affinity and the same 64-bit storage, so to the database they are one type.
//! Every key and count here is an `i64` in Rust and every flag a `bool`, so the declaration says so —
//! `BIGINT` for a key or a size, `BOOLEAN` for a truth value. The one exception is the primary key
//! itself, which must be spelled exactly `INTEGER PRIMARY KEY` to *be* the rowid alias.
//!
//! Two rules keep the constraints compatible with the seams around them:
//!
//! 1. **A `CHECK` must admit its column's own `DEFAULT`.** The `''` a required text column defaults to
//!    is the *not-yet-written* sentinel that lets a migration step's `ALTER TABLE ADD COLUMN`
//!    ([`super::migrate`]) add a `NOT NULL` column to an existing store, and that lets a record be
//!    created field-by-field
//!    (`INSERT INTO <table>(id)` then one `UPDATE` per field). A `CHECK` that rejected `''` would
//!    reject both. So `''` is admitted, and every *other* wrong value is rejected.
//! 2. **A `REFERENCES` is `DEFERRABLE INITIALLY DEFERRED`.** Same reason from the other side: mid-way
//!    through a field-by-field create the reference columns still hold their default — `0` for the
//!    INTEGER `fk!` (rowid aliases start at 1, so `0` is a value no real row holds — the direct analog
//!    of the `''` text sentinel) — and a record referencing its own table (`decision_edge`, decision →
//!    decision) may name a row a bulk projection has yet to write. Deferring the check
//!    to `COMMIT` makes intra-transaction order irrelevant while still refusing to *commit* a dangling
//!    reference — so every write of a reference must sit in a transaction (it does: one logical
//!    operation = one transaction).
//!
//! Deletion is physical (`DELETE`), not a `deleted_at` tombstone, so every reference has to say what
//! happens to it when its parent goes. The rule is that **the schema never silently deletes a row that
//! stands for a concept** (`AMB-D-403`): deleting an entity's subtree is something a delete op does
//! explicitly, in code a reviewer can read, not something a `CASCADE` does behind it. A row a `CASCADE`
//! removed never passed through that op, so there is no place Amenbo could learn it went — and an
//! observation event is appended at the op's write point (`AMB-D-367`), which means a `CASCADE` decides
//! today that nobody will ever be told. The line is therefore drawn by **what the row is**, not by what
//! kind of relation holds it:
//!
//! | what the row is | example | `ON DELETE` |
//! |---|---|---|
//! | a concept someone can point at | a comment, a dependency edge, a decision↔task link, a commit anchor, a classification value | `RESTRICT` (+ the delete op takes the children first) |
//! | Amenbo's own settings for a project | `secret`, `hook_optout`, `harness_consent` | `CASCADE` |
//! | the same settings, written at the **device** layer (`AMB-D-601`) | a `secret` row whose `project_id` is NULL | the cascade never reaches them — no project holds them |
//! | optional entity reference (keep the child, drop the reference) | a record of what an automation run did, pointing out at the task, the step or the file it worked on | `SET NULL` |
//!
//! So `RESTRICT` is what holds the ops to the rule: leave a child behind and the parent's `DELETE` stops
//! there rather than quietly taking it. It bites at the statement even under
//! `DEFERRABLE INITIALLY DEFERRED` — deferral holds the dangling-reference check to `COMMIT`, and this is
//! not that check.
//!
//! `ON UPDATE CASCADE` is uniform and harmless (an `INTEGER` key does not change in place).
//! `attachment.target_id` is polymorphic — no `REFERENCES` can branch on a sibling `target_type`
//! column — so no constraint holds it and the delete ops sweep it by hand. Nor does one hold
//! `automation_run_step.placement_id` and `step_id`, which keep naming the step a run opened after it is
//! gone, or `automation_placement_step.step_id`, which deleting a step sweeps by hand.
//!
//! Enforcement is per-connection (`PRAGMA foreign_keys = ON`, set by `super::engine::init`) and
//! per-table: `CREATE TABLE IF NOT EXISTS` leaves an existing table exactly as it was, so an existing
//! table keeps whatever constraints it was created with. New stores get them from the first row.

/// One column of a read-model table: its name and SQLite type/constraints declaration.
pub struct Column {
    pub name: &'static str,
    /// Type + constraints, e.g. `"TEXT NOT NULL DEFAULT ''"`. Concatenated after the name.
    pub decl: &'static str,
}

/// A record type the engine reads and writes: its name — which is at once its stable dataset key and
/// its read-model table — and its columns. These are the tables `export`/`archive` carry, as opposed to
/// the device-local plain tables.
pub struct Dataset {
    /// The dataset's name — one word for both halves of what it is: the stable key a reader, the change
    /// feed and `sync records` speak, and the read-model table `export` writes. They were once two
    /// fields, and the one entry where they differed sent the two roads out under different names
    /// (`AMB-D-807`).
    pub name: &'static str,
    /// Type-specific columns (the universal [`AUDIT`] columns are appended to every table and are
    /// not repeated here). All are writable through the engine's field-write path; `id` never is.
    pub columns: &'static [Column],
    /// A table-level constraint written after the columns (a composite `UNIQUE`), if it has one — the
    /// same slot [`PlainTable`] carries, and for a reason a record table feels harder. A uniqueness
    /// that has to hold on **every** store can be said in only one place: the two sites that emit DDL
    /// reach disjoint halves of the population — the genesis batch runs before the chain and so may
    /// name none of the columns a step adds, and a step runs on existing stores only — while the
    /// table's own declaration is what *both* build the table from (`AMB-D-735`).
    pub constraint: Option<&'static str>,
}

impl Dataset {
    /// Every column written through the log: the type-specific columns plus the universal audit
    /// columns. Excludes `id` (the row key — never written as a field) and
    /// the implicit PRIMARY KEY. This is the registry's truth for the writable-column whitelist, for what
    /// [`crate::export`] dumps, and for the shape a snapshot is verified against ([`crate::archive`]).
    pub fn all_columns(&self) -> impl Iterator<Item = &'static Column> {
        self.columns.iter().chain(AUDIT)
    }

    /// Is `col` a column this dataset writes through the log? Covers the type-specific columns and
    /// the universal audit columns; `id` is never writable.
    pub fn writable(&self, col: &str) -> bool {
        self.all_columns().any(|c| c.name == col)
    }

    /// This dataset's table and its row key, as the identifiers a statement names them by — the same
    /// [`Table`](super::sql::Table) and [`Col`](super::sql::Col) [`mod@col`] hands every other caller,
    /// for the one caller that cannot use it: the dataset-generic write path
    /// ([`super::StoreEngine::set_field`] and the deletes beside it) reaches a table through this
    /// registry entry, not by naming it in source, so its table and columns are not statically known,
    /// while the one column it does need is the same `INTEGER PRIMARY KEY` on every table.
    pub fn as_table(&self) -> super::sql::Table {
        super::sql::Table::new(self.name, self.name)
    }

    /// This dataset's row key — see [`as_table`](Self::as_table).
    pub fn id_col(&self) -> super::sql::Col<super::sql::Int> {
        super::sql::Col::new(self.name, self.name, "id")
    }
}

/// A table that is not a record: the store's scalars, the change feed, the folder bindings and the
/// device-local task sets. It has no audit columns and no field-write path — the engine's field-write
/// path never touches it — and no `id` surrogate unless the table declares one (which two of them do,
/// having rows something else points at), so it is declared apart from [`DATASETS`], but declared the
/// same way: one line per column, emitting both the DDL and the reader's typed identifier.
pub struct PlainTable {
    /// Table name.
    pub name: &'static str,
    /// The columns, in the order the DDL writes them.
    pub columns: &'static [Column],
    /// A table-level constraint written after the columns (a composite `PRIMARY KEY` or `UNIQUE`), if it
    /// has one.
    pub constraint: Option<&'static str>,
}

const REQ: &str = "TEXT NOT NULL DEFAULT ''"; // required text
const OPT: &str = "TEXT"; // nullable text
const INT_OPT: &str = "BIGINT"; // nullable 64-bit integer (`attachment.size_bytes`)
/// A required whole number that is **not** a key: how many times round a run has been
/// (`automation_run_task.seq`, `automation_run_step.seq`). `0` is the not-yet-written sentinel the
/// other required kinds spell `''`, and a create writes the real number over it — these count from 1.
const COUNT: &str = "BIGINT NOT NULL DEFAULT 0";
/// How many are in an automation's role (`automation_role.headcount`), `1` until written. Its range is
/// checked where it is written (`ops::automation`), not here, so the cap can change without a
/// migration.
const HEADCOUNT: &str = "BIGINT NOT NULL DEFAULT 1";
/// The order an automation's role takes its tasks in (`automation_role.take_order`), `priority` until
/// written — one of `model::TakeOrder`'s words. Which words are taken is held by that type, which the
/// ops write and `hydrate` reads back, not by a `CHECK`, as the headcount's range is.
const TAKE_ORDER: &str = "TEXT NOT NULL DEFAULT 'priority'";
/// How an automation's role starts its round (`automation_role.starts_by`), `task` until written — one
/// of `model::RoleStart`'s words, held by that type as `TAKE_ORDER`'s are.
const ROLE_START: &str = "TEXT NOT NULL DEFAULT 'task'";
/// A polymorphic reference (`attachment.target_id`): a key like `fk!`'s, minus
/// the `REFERENCES` — SQLite cannot branch a constraint on a sibling `target_type` column, so the ops
/// sweep these rows by hand. An integer because every key is one; a TEXT affinity here would
/// coerce the boundary's `i64` back into a decimal string on the way in. Also a key kept as a plain id
/// on purpose — `automation_placement_step.step_id`, which deleting a step sweeps by hand.
const KEY_REF: &str = "BIGINT NOT NULL DEFAULT 0";
/// The nullable half of [`KEY_REF`]: a polymorphic reference that may be unset — `automation_edge.to_id`,
/// where a line that closes or stops the picture goes nowhere. Also `automation_run_step.placement_id` and
/// `step_id`, which keep naming the placement and the step after either is gone. Also
/// `automation_port.rewrites_id`, which keys a port or a file the step is handed as `rewrites_kind` says,
/// and is unset on a port that rewrites nothing.
const KEY_REF_OPT: &str = "BIGINT";
/// Fractional index: ordered by string comparison, never parsed as a number.
const ORDER_KEY: &str = "TEXT NOT NULL DEFAULT ''";
const ORDER_KEY_OPT: &str = "TEXT"; // an unplaced (inbox) task carries no order key
/// A readable, stable identifier: a project's, a classification axis's, one of that axis's values'.
/// Unique within its reach, but never by a `UNIQUE` in *this* decl: SQLite refuses
/// `ALTER TABLE … ADD COLUMN … UNIQUE`, and a migration step adds a column to an existing store that
/// way, so a decl an old store cannot take is a decl the fresh schema must not have either
/// (the two paths have to land on the same table). Where the uniqueness is said instead depends on how
/// far it reaches — a whole-column one is a `CREATE UNIQUE INDEX` in `EXTRA_SQL` (`project`), a
/// composite one is the table's own constraint ([`Dataset::constraint`], the dimension pair).
/// Nullable, so a row mid-create holds no value that could collide with another's.
const SLUG: &str = "TEXT";

// The `GLOB` patterns the timestamp/date `CHECK`s match are spelled out inside `ts!`/`date_opt!`
// below rather than named here: `concat!` (which assembles each column's `decl`) takes string
// literals, not `const` references. An instant is the fixed-width `Timestamp::to_rfc3339_z` form
// (`YYYY-MM-DDThh:mm:ssZ`) — fixed width, so lexical order *is* chronological order and a text range
// scan is a time range scan; a date is the `%Y-%m-%d` day `NaiveDate::to_string` writes.

/// Plain text/integer column: `title: col(REQ)`.
macro_rules! col {
    ($name:ident, $decl:ident) => {
        Column { name: stringify!($name), decl: $decl }
    };
}

/// Required instant. Admits `''`, the not-yet-written sentinel (see the module rules).
macro_rules! ts {
    ($name:ident) => {
        Column {
            name: stringify!($name),
            decl: concat!(
                "TEXT NOT NULL DEFAULT '' CHECK(", stringify!($name), " = '' OR ", stringify!($name), " GLOB '",
                "[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z", "')"
            ),
        }
    };
}

/// Nullable instant (`completed_at`, `decided_at`). `NULL` satisfies a `CHECK` without a null guard,
/// so unset needs no clause of its own.
macro_rules! ts_opt {
    ($name:ident) => {
        Column {
            name: stringify!($name),
            decl: concat!(
                "TEXT CHECK(", stringify!($name), " GLOB '",
                "[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z", "')"
            ),
        }
    };
}

/// `ts_opt!` for the instant half of a day-or-instant pair (`AMB-D-1082`): `start_at` beside
/// `start_on`, `due_at` beside `due_on`. The second `CHECK` refuses a row that fills both. It names the
/// other column from a column's own declaration, which SQLite allows, so a migration step adds it with a
/// plain `ALTER TABLE … ADD COLUMN` where a table constraint would need the table rebuilt.
macro_rules! ts_opt_apart {
    ($name:ident, $day:ident) => {
        Column {
            name: stringify!($name),
            decl: concat!(
                "TEXT CHECK(", stringify!($name), " GLOB '",
                "[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z", "') ",
                "CHECK(", stringify!($day), " IS NULL OR ", stringify!($name), " IS NULL)"
            ),
        }
    };
}

/// Nullable calendar day — a *day*, never an instant (`due_on` is not `completed_at`).
macro_rules! date_opt {
    ($name:ident) => {
        Column {
            name: stringify!($name),
            decl: concat!(
                "TEXT CHECK(", stringify!($name), " GLOB '",
                "[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]", "')"
            ),
        }
    };
}

/// Required closed value set, as the model's snake_case wire strings. Admits `''` (see the rules).
macro_rules! enum_col {
    ($name:ident, $($v:literal),+ $(,)?) => {
        Column {
            name: stringify!($name),
            decl: concat!("TEXT NOT NULL DEFAULT '' CHECK(", stringify!($name), " IN (''", $(", '", $v, "'",)+ "))"),
        }
    };
}

/// Nullable closed value set (an unset priority, an unset actor facet).
macro_rules! enum_opt {
    ($name:ident, $first:literal $(, $rest:literal)* $(,)?) => {
        Column {
            name: stringify!($name),
            decl: concat!(
                "TEXT CHECK(", stringify!($name), " IN ('", $first, "'", $(", '", $rest, "'",)* "))"
            ),
        }
    };
}

/// Truth value stored as `0`/`1` — not "any integer".
macro_rules! bool_col {
    ($name:ident) => {
        Column {
            name: stringify!($name),
            decl: concat!("BOOLEAN NOT NULL DEFAULT 0 CHECK(", stringify!($name), " IN (0, 1))"),
        }
    };
}

/// Nullable content address: blake3 as 64 lower-case hex digits, matching the blob's file name.
macro_rules! hash_opt {
    ($name:ident) => {
        Column {
            name: stringify!($name),
            decl: concat!(
                "TEXT CHECK(length(", stringify!($name), ") = 64 AND NOT ", stringify!($name), " GLOB '*[^0-9a-f]*')"
            ),
        }
    };
}

/// Required reference to `<parent>(id)` (an `i64` key). Deferred, so a field-by-field create may pass
/// through the `0` default (the not-yet-written sentinel — no real row holds `0`, ids start at 1) and a
/// bulk projection need not order parents before children — but the transaction cannot commit while the
/// reference dangles. `$on_delete` is what happens to this row when its parent is deleted — see the
/// module's delete policy above.
macro_rules! fk {
    ($name:ident, $parent:literal, $on_delete:literal) => {
        Column {
            name: stringify!($name),
            decl: concat!(
                "BIGINT NOT NULL DEFAULT 0 REFERENCES ", $parent, "(id) ",
                "ON DELETE ", $on_delete, " ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED"
            ),
        }
    };
}

/// Nullable reference to `<parent>(id)` (an integer key) — an unplaced task's project, a decision
/// that supersedes none. NULL is the unset value, so it needs no sentinel default.
macro_rules! fk_opt {
    ($name:ident, $parent:literal, $on_delete:literal) => {
        Column {
            name: stringify!($name),
            decl: concat!(
                "BIGINT REFERENCES ", $parent, "(id) ",
                "ON DELETE ", $on_delete, " ON UPDATE CASCADE DEFERRABLE INITIALLY DEFERRED"
            ),
        }
    };
}

/// The actor facet: the whole subject signal a record carries.
macro_rules! actor_kind {
    ($name:ident) => {
        enum_opt!($name, "human", "ai")
    };
}

/// One registry line → its [`Column`] (the DDL half of what a line declares).
macro_rules! column {
    ($name:ident : col($decl:ident))                     => { col!($name, $decl) };
    ($name:ident : ts)                                   => { ts!($name) };
    ($name:ident : ts_opt)                               => { ts_opt!($name) };
    ($name:ident : ts_opt_apart($day:ident))             => { ts_opt_apart!($name, $day) };
    ($name:ident : date_opt)                             => { date_opt!($name) };
    ($name:ident : bool_col)                             => { bool_col!($name) };
    ($name:ident : hash_opt)                             => { hash_opt!($name) };
    ($name:ident : actor_kind)                           => { actor_kind!($name) };
    ($name:ident : enum_col($($v:literal),+ $(,)?))      => { enum_col!($name, $($v),+) };
    ($name:ident : enum_opt($($v:literal),+ $(,)?))      => { enum_opt!($name, $($v),+) };
    ($name:ident : fk($parent:literal, $od:literal))     => { fk!($name, $parent, $od) };
    ($name:ident : fk_opt($parent:literal, $od:literal)) => { fk_opt!($name, $parent, $od) };
}

/// The same registry line → the **type** of the column it declares (the other half). What SQLite
/// stores, not what the column means: a day, an instant, an enum and a hash are all
/// [`Text`](crate::store_engine::sql::Text) — the shape that tells them apart is the `CHECK` in the
/// line above. The nullability half comes from the same line: a reader that maps a row into a struct
/// has to pick `String` or `Option<String>`, and the registry is the one that knows which — the
/// `*_opt` kinds and the nullable text decls (`OPT`, `SLUG`, `ORDER_KEY_OPT`, `INT_OPT`) admit `NULL`,
/// and everything else is declared `NOT NULL`. Getting it wrong would be an `InvalidColumnType` on the
/// first row that happens to hold no value; here it does not compile
/// ([`Read`](crate::store_engine::sql::Read)).
macro_rules! column_type {
    ($name:ident : col(REQ))            => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Text> };
    ($name:ident : col(OPT))            => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Text, $crate::store_engine::sql::Nullable> };
    ($name:ident : col(SLUG))           => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Text, $crate::store_engine::sql::Nullable> };
    ($name:ident : col(ORDER_KEY))      => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Text> };
    ($name:ident : col(ORDER_KEY_OPT))  => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Text, $crate::store_engine::sql::Nullable> };
    ($name:ident : col(INT_OPT))        => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Int, $crate::store_engine::sql::Nullable> };
    ($name:ident : col(KEY_REF))        => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Int> };
    ($name:ident : col(KEY_REF_OPT))    => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Int, $crate::store_engine::sql::Nullable> };
    ($name:ident : col(COUNT))          => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Int> };
    ($name:ident : col(HEADCOUNT))      => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Int> };
    ($name:ident : col(TAKE_ORDER))     => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Text> };
    ($name:ident : col(ROLE_START))     => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Text> };
    ($name:ident : ts)                  => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Text> };
    ($name:ident : ts_opt)              => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Text, $crate::store_engine::sql::Nullable> };
    ($name:ident : ts_opt_apart($day:ident)) => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Text, $crate::store_engine::sql::Nullable> };
    ($name:ident : date_opt)            => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Text, $crate::store_engine::sql::Nullable> };
    ($name:ident : hash_opt)            => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Text, $crate::store_engine::sql::Nullable> };
    ($name:ident : actor_kind)          => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Text, $crate::store_engine::sql::Nullable> };
    ($name:ident : enum_col($($v:literal),+ $(,)?)) => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Text> };
    ($name:ident : enum_opt($($v:literal),+ $(,)?)) => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Text, $crate::store_engine::sql::Nullable> };
    ($name:ident : bool_col)            => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Bool> };
    ($name:ident : fk($parent:literal, $od:literal))     => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Int> };
    ($name:ident : fk_opt($parent:literal, $od:literal)) => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Int, $crate::store_engine::sql::Nullable> };
}

/// The registry itself: each line declares one column **once**, and both things a column is are
/// generated from it — the DDL ([`DATASETS`], whence `CREATE TABLE` and the write whitelist) and the
/// typed identifier readers name it by ([`mod@col`]). They cannot drift, because there is no second place
/// to say it: renaming a column here is a compile error at every reader that still spells the old name.
/// An entry opens with one word, which is the dataset's key *and* its table — they were once declared
/// separately, and the single entry where they differed is what `AMB-D-807` folded. A line inside is
/// `<column>: <kind>`; the kinds are the constructors above. Every table also gets `id` and the universal
/// [`AUDIT`] columns without declaring them. A table-level constraint follows the braces as
/// `=> "<sql>"`, the way a plain table's does ([`Dataset::constraint`]).
macro_rules! datasets {
    ($(#[$meta:meta])* $($table:ident { $($cname:ident : $ckind:tt $(($($cargs:tt)*))?),+ $(,)? } $(=> $tc:literal)?)+) => {
        $(#[$meta])*
        pub const DATASETS: &[Dataset] = &[
            $(Dataset {
                name: stringify!($table),
                columns: &[$(column!($cname : $ckind $(($($cargs)*))?)),+],
                constraint: { #[allow(unused_mut, unused_assignments)] let mut c = None; $(c = Some($tc);)? c },
            }),+
        ];

        /// The registry's columns as **typed identifiers**, one module per table, generated from the
        /// same lines the DDL comes from — so a `Col` a reader can name is a column the store has.
        /// Reached through [`mod@col`], which holds these beside the plain tables' columns.
        #[doc(hidden)]
        pub mod record_cols {
            $(
                #[doc = concat!("The columns of `", stringify!($table), "`.")]
                pub mod $table {
                    /// This table's columns, each carrying its type and the qualifier they were asked
                    /// for. `Copy`, so naming one twice in a query costs nothing.
                    #[derive(Debug, Clone, Copy)]
                    pub struct Cols {
                        /// The table these columns are of, under the qualifier they were asked for —
                        /// what a `FROM` / `JOIN` names it by, so the alias is stated once.
                        pub table: $crate::store_engine::sql::Table,
                        /// The row key: an `INTEGER PRIMARY KEY` — the conversational number.
                        pub id: $crate::store_engine::sql::Col<$crate::store_engine::sql::Int>,
                        $(pub $cname: column_type!($cname : $ckind $(($($cargs)*))?),)+
                        /// When the row was created (universal audit column).
                        pub created_at: $crate::store_engine::sql::Col<$crate::store_engine::sql::Text>,
                        /// When the row was last written (universal audit column).
                        pub updated_at: $crate::store_engine::sql::Col<$crate::store_engine::sql::Text>,
                    }

                    /// This table's columns, qualified by `q` — the table's own name, or the alias the
                    /// query gave it (`of("t")` → `t.status`), along with the table itself under that
                    /// same alias.
                    pub const fn of(q: &'static str) -> Cols {
                        Cols {
                            table: $crate::store_engine::sql::Table::new(stringify!($table), q),
                            id: $crate::store_engine::sql::Col::new(stringify!($table), q, "id"),
                            $($cname: $crate::store_engine::sql::Col::new(stringify!($table), q, stringify!($cname)),)+
                            created_at: $crate::store_engine::sql::Col::new(stringify!($table), q, "created_at"),
                            updated_at: $crate::store_engine::sql::Col::new(stringify!($table), q, "updated_at"),
                        }
                    }

                    /// The columns spelled with the table's own name — for a query that does not alias it.
                    pub const ALL: Cols = of(stringify!($table));
                }
            )+
        }
    };
}

/// A **plain table**'s column declaration → the DDL it emits. The type word is the column's own
/// (`INTEGER` and `BIGINT` are both integers to Rust, but not to the store's key space); anything the
/// line adds in parentheses (a `PRIMARY KEY`, an `AUTOINCREMENT`) is written verbatim after it —
/// `NOT NULL` is not one of those things, because the type word says it: a plain column is `NOT NULL`
/// unless its kind ends in `_opt`, and the DDL is emitted to match, since the same word decides what
/// the column reads and writes as (`plain_type!`). Spelled in the constraint literal instead, the two
/// could disagree, and a registry that says a column's nullability twice can say it two ways.
macro_rules! plain_decl {
    (text)                => { "TEXT NOT NULL" };
    (text, $c:literal)    => { concat!("TEXT ", $c, " NOT NULL") };
    (text_opt)            => { "TEXT" };
    (integer)             => { "INTEGER NOT NULL" };
    (integer, $c:literal) => { concat!("INTEGER ", $c, " NOT NULL") };
    (bigint)              => { "BIGINT NOT NULL" };
    (bigint, $c:literal)  => { concat!("BIGINT ", $c, " NOT NULL") };
    (bigint_opt)          => { "BIGINT" };
    (bigint_opt, $c:literal) => { concat!("BIGINT ", $c) };
}

/// The same line → the **type** of the column it declares, the way [`column_type!`] does for the
/// registry: what SQLite stores, whether it admits `NULL` — and nothing about what the column means.
/// The kind word alone decides both halves, which is what keeps the DDL and the type from drifting
/// (see `plain_decl!`). A nullable kind the store has no column of yet (`integer_opt`) has no arm:
/// declaring one is a compile error until the arm is written, not a column silently typed `NOT NULL`.
macro_rules! plain_type {
    (text)     => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Text> };
    (text_opt) => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Text, $crate::store_engine::sql::Nullable> };
    (integer) => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Int> };
    (bigint)  => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Int> };
    (bigint_opt) => { $crate::store_engine::sql::Col<$crate::store_engine::sql::Int, $crate::store_engine::sql::Nullable> };
}

/// The plain tables, declared the way the registry declares a record's: one line per column, from which
/// both the DDL ([`PLAIN_TABLES`]) and the typed identifier readers name it by ([`mod@col`]) are
/// generated — so these tables cannot drift from their readers either. A line is
/// `<column>: <type>("<constraints>")`, the constraints written verbatim after the type word;
/// a table-level constraint follows the braces as `=> "<sql>"`. Nothing is added implicitly —
/// that is what makes a table *plain*: it gets no audit columns, and no `id` surrogate unless it declares
/// one, because it is not a record (see each table's own note below).
macro_rules! plain_tables {
    ($($(#[$meta:meta])* $table:ident { $($cname:ident : $ckind:ident $(($cc:literal))?),+ $(,)? } $(=> $tc:literal)?)+) => {
        /// The tables that are **not** records: they carry no audit columns and no field-write path, so
        /// the engine's field-write machinery never touches them and they are not [`DATASETS`] entries.
        /// Their DDL is generated from the declarations below, as the registry's is.
        pub const PLAIN_TABLES: &[PlainTable] = &[
            $(PlainTable {
                name: stringify!($table),
                columns: &[$(Column { name: stringify!($cname), decl: plain_decl!($ckind $(, $cc)?) }),+],
                constraint: { #[allow(unused_mut, unused_assignments)] let mut c = None; $(c = Some($tc);)? c },
            }),+
        ];

        /// The plain tables' columns as typed identifiers. Reached through [`mod@col`].
        #[doc(hidden)]
        pub mod plain_cols {
            $(
                $(#[$meta])*
                pub mod $table {
                    /// This table's columns, each carrying its type and the qualifier they were asked for.
                    #[derive(Debug, Clone, Copy)]
                    pub struct Cols {
                        /// The table these columns are of, under the qualifier they were asked for —
                        /// what a `FROM` / `JOIN` names it by, so the alias is stated once.
                        pub table: $crate::store_engine::sql::Table,
                        $(pub $cname: plain_type!($ckind),)+
                    }

                    /// This table's columns, qualified by `q` — the table's own name, or the alias the
                    /// query gave it — along with the table itself under that same alias.
                    pub const fn of(q: &'static str) -> Cols {
                        Cols {
                            table: $crate::store_engine::sql::Table::new(stringify!($table), q),
                            $($cname: $crate::store_engine::sql::Col::new(stringify!($table), q, stringify!($cname)),)+
                        }
                    }

                    /// The columns spelled with the table's own name — for a query that does not alias it.
                    pub const ALL: Cols = of(stringify!($table));
                }
            )+
        }
    };
}

/// Every table's columns as typed identifiers, in **one** namespace: the record tables (from
/// [`DATASETS`]) and the plain ones (from [`PLAIN_TABLES`]). A reader names a column the same way on
/// either side — which side a table is on is the engine's business, not the reader's. A query names
/// its tables by alias, so the columns are handed out qualified: `of("t")` gives back `task`'s columns
/// spelled `t.title`, `t.status`, …, while each module's `ALL` const spells them with the table's own
/// name.
pub mod col {
    pub use super::plain_cols::*;
    pub use super::record_cols::*;
}

/// Timestamp/audit columns shared by every record (stored as RFC3339 TEXT). There is no `deleted_at`:
/// a delete is a physical `DELETE`, so a row that exists is a row that is live, and no read carries a
/// liveness predicate.
const AUDIT: &[Column] = &[ts!(created_at), ts!(updated_at)];

datasets! {
    /// The record types and their read-model columns (faithful subsets of [`crate::model`]).
    /// **Superset invariant:** this registry is the upper bound of every read-model table — a live
    /// table holds a *subset* of the columns declared here, never more. Declaring a column here is what a
    /// **new** store is born with; what restores the equality on a store an older build left behind is a
    /// numbered step in the version chain ([`super::migrate`]) that adds it — nothing runs on open. So
    /// adding a column is two things, and a column added here alone is one an existing store never grows
    /// (it fails at the first read with `no such column`).
    ///
    /// Two corollaries the registry alone cannot enforce, kept honest by tests
    /// instead: (a) the projection ([`super::record`]) must *write* every column declared here (a
    /// column that exists but is never populated is a silent gap); (b) round-trip tests must build
    /// their oracle independently of the code under test and seed non-empty values, or an
    /// empty-vs-empty compare hides a dropped column.

    project {
        name: col(REQ),
        notes: col(REQ),
        color: col(OPT),
        // The image a project shows for itself, and the original it was baked from (`AMB-D-839`): a
        // small `data:image/…` URL, and the BLAKE3 hash naming the original in the blob store. The
        // pair is the same one the facet avatars keep in config; here it is a project's own row.
        icon: col(OPT),
        icon_source: col(OPT),
        default_view: enum_col("list", "board", "calendar", "timeline"),
        archived: bool_col,
        order_key: col(ORDER_KEY),
        slug: col(SLUG),
    }

    task {
        title: col(REQ),
        notes: col(REQ),
        subtype: enum_col("default", "milestone"),
        // There is no separate "done" column: completion is derived from `status == 'done'`.
        completed_at: ts_opt,
        // Two of these are terminals — `done` (carried out) and `rejected` (decided against). Widening a
        // closed set is not a column addition, so the step that carries it rewrites the `CHECK` a store
        // already has rather than adding anything (`super::migrate`, v9).
        status: enum_col("todo", "in_progress", "done", "blocked", "rejected"),
        // When `status` last changed — stamped on a status transition only (`ops::task::set_status`), so
        // it answers "when did the current status begin" where `updated_at` (moved by any write) cannot.
        // Nullable: a task from a store that predates the column was never stamped (`AMB-D-366`).
        status_changed_at: ts_opt,
        // Is the task still being put together? The fourth premise of `ready` (`AMB-D-553`) — a draft is
        // visible everywhere but cannot be reserved (`AMB-D-555`), which is why it sits here rather than
        // widening `status`. False is "the creation is finished", and it is what an existing row means: a
        // task written before this column was declared was never a draft.
        draft: bool_col,
        created_by_kind: actor_kind,
        assignee_kind: actor_kind,
        // When the present assignee was put on the task: overwritten as the assignee changes and emptied as
        // it is taken off (`ops::task::set_assignee`). One instant and no history (`AMB-D-59`) — the
        // changes themselves are lines of the activity ledger. NULL is a task nobody is on, and one whose
        // assignment the ledger no longer held when the column was added.
        assigned_at: ts_opt,
        // When the task starts and when it is due, each a day or an instant and never both
        // (`AMB-D-1082`): the day in `_on`, the instant in `_at`. Read as one value, `model::Schedule`.
        start_on: date_opt,
        due_on: date_opt,
        start_at: ts_opt_apart(start_on),
        due_at: ts_opt_apart(due_on),
        priority: enum_opt("high", "medium", "low"),
        // A task has exactly one home, so its project and order key live on the task itself rather
        // than on a 1:1 satellite row. Both are nullable — an unplaced (inbox) task carries NULL,
        // including `order_key`.
        project_id: fk_opt("project", "RESTRICT"),
        order_key: col(ORDER_KEY_OPT),
        // Which of the project's bound folders this task is worked in (`AMB-D-648`) — a
        // `binding_project_dir` row by its `id`, so moving or renaming the folder leaves the pointer
        // standing where a path string would break. NULL is a task that names no folder, which is every
        // task unless someone said otherwise: the place is never inferred from where a task was filed.
        //
        // No `REFERENCES binding_project_dir(id)`, unlike every other key here. The bindings are
        // device-local and `export` leaves them behind, while a task travels — so a constraint would make
        // this column mean "a folder *this machine* has", and a restore elsewhere would have to either
        // fail or drop the value. Instead the id is read for what the task's own project still offers
        // (`crate::view::task_detail`), and an id that answers to nothing reads as no folder at all.
        at_binding_id: col(INT_OPT),
        // The role this task is worked under — an `automation_role` of an automation in the task's own
        // project. Kept apart from `assignee_kind`: handing a task back to a person writes the assignee
        // and leaves this alone. NULL is a task with no role. `RESTRICT`, so a role is taken off the
        // tasks that name it before it goes (`ops::automation`).
        role_id: fk_opt("automation_role", "RESTRICT"),
        // The step of an automation run this task was filed in, where one was — an AI step's terminal, a
        // script step's program, or the built-in that files a task. The step execution and not the run:
        // a run walks several steps, and the run is read off the step (`automation_run_step.run_id`).
        // NULL is every task filed outside a run. `SET NULL` for the reason the comment's provenance
        // is (`task_comment.automation_run_step_id`): the task has to outlive the run it came from.
        made_in_run_step_id: fk_opt("automation_run_step", "SET NULL"),
    }

    decision {
        project_id: fk("project", "RESTRICT"),
        title: col(REQ),
        body: col(REQ),
        // The two ways a decision ends, and there is no third (`AMB-D-918`): saving one decides it, so
        // no value here names the stage before the verdict — `draft` below does. `superseded` is not a
        // state either — it is the far end of a `supersedes` edge, and currency is derived
        // (`current` = no live `supersedes` edge names this decision), never stored.
        status: enum_col("decided", "rejected"),
        // Is the decision still being written? A premise of `ready` on the task side, exactly as
        // `task.draft` is (`AMB-D-553`, `AMB-D-918`) — so it sits here rather than widening `status`,
        // and the two sides of the store answer "still being put together" the same way. False is
        // "the writing is finished", and it is what an existing row means: a decision written before
        // this column was declared was never a draft.
        draft: bool_col,
        // When `status` last changed — stamped on a status transition only (`ops::decision`), the mirror of
        // `task.status_changed_at`. `decided_at` cannot stand in for it: a reopen clears that one, and a
        // reopened decision is exactly what the comparison has to date (`AMB-D-373`). Nullable in the decl
        // because `ALTER TABLE ADD COLUMN` starts every existing row at NULL; the step that adds it
        // backfills them all in the same transaction, so no live row is left holding NULL.
        status_changed_at: ts_opt,
        decided_at: ts_opt,
        decided_by: col(OPT),
    }
    // Decision→decision edges: the closed, typed set of relations between decisions, one row per edge —
    // the shape `task_dependency` and `decision_task_link` already have, so a decision may point at many
    // others. The edge always runs new → old (`decision_id` authored it, `target_decision_id` is the
    // older one it names); the reverse view (who superseded me) is derived by looking the target up, and
    // the target's own row is never rewritten. `kind` is the behaviour that distinguishes them — how the
    // target is to be read from now on: a `supersedes` target is historicised (stop reading it), an
    // `amends` target stays current (read both together), a `builds_on` target stays current and is read
    // *first* (this decision stands on it, so overturning it puts this one up for review).
    // `decision_edge_pair` (below) keeps a pair from carrying two kinds at once — `supersedes`/`amends`
    // contradict, and both imply `builds_on`, so there is never a second edge to draw.
    decision_edge {
        decision_id: fk("decision", "RESTRICT"),
        target_decision_id: fk("decision", "RESTRICT"),
        kind: enum_col("supersedes", "amends", "builds_on"),
        // When the edge came to carry the `kind` it carries now — the third of the premise-change intent
        // columns (`AMB-D-372`), beside `task_dependency.established_at` and `decision_task_link.linked_at`.
        // It is what dates a supersession: the target's own row is never rewritten, so nothing on the
        // premise side records *when* it stopped being current, and its `status_changed_at` does not move
        // (being superseded is an edge, not a status). Re-stamped when a pair's kind is rewritten in place,
        // because a `builds_on` promoted to `supersedes` began superseding at the promotion, not at the
        // original insert. Nullable for the reason the other two are: `ALTER TABLE ADD COLUMN` starts every
        // existing row at NULL, and the step that adds it seeds them in the same transaction.
        drawn_at: ts_opt,
    }

    decision_task_link {
        decision_id: fk("decision", "RESTRICT"),
        task_id: fk("task", "RESTRICT"),
        // When the link was drawn — the intent column the premise-change judgement dates a link by
        // (`AMB-D-372`). `created_at` is a record column and stays out of that judgement even though this
        // row is append-only: the threat is an out-of-band batch or restore rewriting record columns, which
        // "the app has no UPDATE path" does not defend against. Fixed at insert (`ops::decision::link`) and
        // never rewritten. Nullable for the reason `decision.status_changed_at` is: `ALTER TABLE ADD COLUMN`
        // starts every existing row at NULL, and the step that adds it backfills them in the same
        // transaction, so no live row is left holding one.
        linked_at: ts_opt,
    }

    // Permanent task comments. A comment is always task-scoped and always carries a body.
    task_comment {
        task_id: fk("task", "RESTRICT"),
        author_kind: actor_kind,
        text: col(REQ),
        // When the comment was posted — the intent column that dates it against the task's
        // `status_changed_at`, so a holder can be shown what arrived after they reserved (`AMB-D-963`).
        // `created_at` stays out of that judgement for the reason the premise edges' columns exist
        // (`AMB-D-372`): it is a record column an out-of-band batch or restore may rewrite. Fixed at
        // insert (`ops::comment`) and never rewritten — an edit moves `edited_at`, not this. Nullable
        // because `ALTER TABLE ADD COLUMN` starts every existing row at NULL; the step that adds it
        // seeds them in the same transaction.
        posted_at: ts_opt,
        // When the body was rewritten in place, if it ever was — the "edited" mark a reader needs to
        // see that the line no longer says what it said. `updated_at` cannot answer this: an instant is
        // second-resolution, so an edit within the same second leaves it equal to `created_at`.
        // NULL = never edited.
        edited_at: ts_opt,
        // Which step of which automation run wrote this comment, where one did. NULL is every comment a
        // person wrote, and also the ones an AI typed itself while a step of a run had the terminal —
        // what this records is the step's own report being carried onto the task, not who was at the
        // keyboard. The run's id alone would not answer it: a run walks several tasks in turn, so the
        // step *execution* is the smallest thing that says which of them a report was about.
        //
        // `SET NULL` and not `RESTRICT`, the one reference in the registry the delete policy's last row
        // is written for: the comment is the task's and has to outlive the run it came from, so a run
        // that goes leaves the line standing with its provenance dropped rather than taking it along.
        automation_run_step_id: fk_opt("automation_run_step", "SET NULL"),
    }

    // Permanent comments on a decision record. Mirrors `task_comment`, but kept a **separate** table
    // rather than a polymorphic shared one so each row holds a real FK (`decision_id → decision.id`).
    decision_comment {
        decision_id: fk("decision", "RESTRICT"),
        author_kind: actor_kind,
        text: col(REQ),
        // The edit stamp, for the same reason as `task_comment`.
        edited_at: ts_opt,
    }

    task_dependency {
        task_id: fk("task", "RESTRICT"),
        blocked_by_id: fk("task", "RESTRICT"),
        created_by_kind: actor_kind,
        // When the edge was established — the twin of `decision_task_link.linked_at`, and for the same
        // reason (`AMB-D-372`): the premise-change judgement dates an edge by this column, never by
        // `created_at`. Fixed at insert (`ops::dependency::add`), nullable only so the migration that adds
        // it can backfill.
        established_at: ts_opt,
    }

    // A git commit SHA a task carries (1 task : many commits). Amenbo stores the SHA as an opaque
    // string and never reads git — the anchor from history back to a task. `sha` is the full-length
    // lower-case hex the ops layer normalises to and admits at the door (40 = SHA-1, 64 = SHA-256);
    // short forms, refs and revisions are refused before they can land.
    task_commit {
        task_id: fk("task", "RESTRICT"),
        sha: col(REQ),
        created_by_kind: actor_kind,
    }

    // The session a task was made in (`AMB-D-897`) — one row a task, or none for a task made outside
    // the talk window. What is kept is the pane rather than the terminal: a pane outlives every
    // terminal opened in it, so it is the thing a reader can still be taken back to
    // (`amenbo_core::session::PANE_VAR`).
    //
    // **Three values, because no one of them answers on its own.** `pane` finds the pane while it is
    // open. `pane_resume` opens the conversation again where the pane has been closed — a session id
    // for most providers, the path of a home of its own for the two that come back by a place
    // (`crate::frames::SavedPane::resume`). `pane_name` is what is left when neither can be reached:
    // the original complaint was "which session made this decision", and a name answers that even
    // when nothing can be opened. The two after the first are nullable because a pane may carry
    // neither — one nobody has named, at a plain prompt, has only its id.
    //
    // **A table rather than columns on `task`**, which is what lets the road out leave it: nothing
    // here means anything on another device, and `WITHHELD_ON_THE_WAY_OUT` works per table
    // (`crate::export`). `RESTRICT` and not `CASCADE`, like the commit anchor beside it: this row
    // stands for something a screen points at, so the delete op takes it in code a reviewer can read.
    task_made_in {
        task_id: fk("task", "RESTRICT"),
        pane: col(REQ),
        pane_name: col(OPT),
        pane_resume: col(OPT),
    }

    // The decision's side of the same record. A table of its own rather than a `target_type` arm, for
    // the reason `decision_comment` is one beside `task_comment`: a task and a decision are different
    // entities, and keeping them apart is what lets each end hold a real FK.
    decision_made_in {
        decision_id: fk("decision", "RESTRICT"),
        pane: col(REQ),
        pane_name: col(OPT),
        pane_resume: col(OPT),
    }

    // The unified dimension model: three datasets that put every classification axis on one mechanism.
    // Every axis is a plain user-editable one — there are no built-in fixed axes (no `kind`), no locked
    // values, no stable keys (no `builtin_key`). There are still no tags: `cardinality` is the axis's own
    // answer to how many of its values one record may hold (`AMB-D-826`), so an axis that admits several
    // is a declared set of choices and not a free-form topic name — that is still found through the word
    // index (`search`). `ordered` says whether the axis's values have an order;
    // `role` is what nominates one axis as the project's time axis; `show_on_card` is whether a task's
    // value on this axis belongs on its card (a property of the axis, not of the device — `AMB-D-651`);
    // `required` is whether a task may finish its creation without a value here (`AMB-D-734`);
    // `applies_to` is which of the two entities the axis classifies at all (`AMB-D-789`).
    dimension {
        project_id: fk("project", "RESTRICT"),
        name: col(REQ),
        notes: col(REQ),
        // How many of the axis's values one record may hold (`AMB-D-826`). `single` is where every axis
        // starts; `multi` is the axis's own answer that a record may sit on several of its values at once.
        cardinality: enum_col("single", "multi"),
        ordered: bool_col,
        // What this axis is nominated as: the project's time axis, or the one whose values can be
        // closed (`AMB-D-829`). One role per axis — model.rs says why the two do not overlap.
        role: enum_col("none", "time_axis", "closable"),
        show_on_card: bool_col,
        required: bool_col,
        // Which side this axis means anything on — `task`, `decision` or `both` (`AMB-D-789`). Unlike
        // the two flags above it starts on the *wide* side, so an axis nobody narrowed classifies both
        // (model.rs states why). The `''` here is the not-yet-written sentinel every required column
        // carries, not a fourth value: `ops::dimension` writes one of the three at create.
        applies_to: enum_col("task", "decision", "both"),
        // Whether a task on this axis waits for the values ordered before its own to close
        // (`AMB-D-990`). Off where every axis starts; model.rs says which axes may carry it.
        sequential: bool_col,
        order_key: col(ORDER_KEY),
        // The axis's readable, stable key — what names it outside Amenbo, where a Japanese display name
        // with spaces in it cannot go and `AMB-DIM-7` can go but says nothing (`AMB-D-735`). Unique per
        // project, which is the reach a name has too. Nullable for the reason `SLUG` states, and derived
        // from the id (`d<id>`) rather than from the name: `slug::base` folds a name with no ASCII in it
        // to one word, so every axis in this store would be born the same.
        slug: col(SLUG),
    } => "UNIQUE (project_id, slug)"

    dimension_value {
        dimension_id: fk("dimension", "RESTRICT"),
        name: col(REQ),
        order_key: col(ORDER_KEY),
        // The value's own readable key, `dimension.slug`'s counterpart — unique within the axis, since
        // that is where a value's name is unique too. Derived from the id (`v<id>`) when nobody names one.
        slug: col(SLUG),
        // The period of a `role: time_axis` value (a day, like `task.start_on`). Every value carries
        // the columns; only a time_axis axis gives them meaning (model.rs).
        start_on: date_opt,
        end_on: date_opt,
        // Is this value retired from what a record is newly filed under (`AMB-D-829`)? The payload of
        // the `role: closable` axis, carried on every value the way the period above is — closing one
        // is what asks for the role (`ops::dimension`), the column merely holds the answer. A closed
        // value keeps its name, its key and its place, so `UNIQUE (dimension_id, slug)` and the order
        // below go on counting it: reopening has to find it where it was.
        closed: bool_col,
        // When `closed` last flipped — stamped by `ops::dimension::value_set_closed` on a move only, never by
        // a rename or a reorder, so it answers "was this value reopened after a task was reserved?"
        // (`AMB-D-990`, dated the way `AMB-D-372` dates every premise). Nullable: a value no close or reopen
        // has touched since the column arrived has nothing to date, and reads as predating every task.
        closed_changed_at: ts_opt,
    } => "UNIQUE (dimension_id, slug)"

    task_dimension_value {
        task_id: fk("task", "RESTRICT"),
        // Denormalised so the (task,dimension) single-select constraint and axis filters query
        // the row directly without joining through `dimension_value` (model.rs).
        dimension_id: fk("dimension", "RESTRICT"),
        value_id: fk("dimension_value", "RESTRICT"),
    }

    // The decision's side of the same mechanism (`AMB-D-781`). A table of its own rather than a
    // `target_type` arm on `task_dimension_value`: a task and a decision are different entities, and
    // keeping them apart is what lets each end hold a real FK instead of a polymorphic id nothing can
    // constrain — the division `decision_comment` already draws beside `task_comment`.
    // **The values are shared.** A decision answers an axis with one of the axis's own values, never with
    // a value raised for decisions, so `dimension` and `dimension_value` are untouched by this and one
    // axis reads the same on both sides.
    decision_dimension_value {
        decision_id: fk("decision", "RESTRICT"),
        // Denormalised for the reason the task side's is: the (decision,dimension) single-select
        // constraint and the axis filters read the row without joining through `dimension_value`.
        dimension_id: fk("dimension", "RESTRICT"),
        value_id: fk("dimension_value", "RESTRICT"),
    }

    // Two-mode attachment (`blob` ingest / `url` link). The target is polymorphic
    // (`target_type` / `target_id`). Blob bytes never land here — the truth source carries only the
    // metadata; the content-addressed bytes live out-of-band.
    attachment {
        // The fifth kind is not a record a person wrote: it is one step of one automation run, and what
        // hangs off it is the file that step produced (`automation_run_value.attachment_id`). Without
        // it there is nowhere in the store for those bytes to live. The sixth is the run as a whole:
        // a file the trigger that started it handed on (`AMB-D-1133`). The seventh is a pending start of
        // a role started by a trigger: a file the trigger handed on, kept until a round takes it
        // (`AMB-D-1264`).
        target_type: enum_col(
            "task",
            "decision",
            "task_comment",
            "decision_comment",
            "automation_run_step",
            "automation_run",
            "automation_pending_start",
        ),
        // Polymorphic — no `REFERENCES` can branch on a sibling `target_type` column.
        target_id: col(KEY_REF),
        kind: enum_col("blob", "url"),
        // Blob-mode metadata (null in url mode): content-address + original filename + mime + size.
        blob_hash: hash_opt,
        filename: col(OPT),
        mime: col(OPT),
        size_bytes: col(INT_OPT),
        // Url-mode external link (null in blob mode).
        url: col(OPT),
        created_by_kind: actor_kind,
        order_key: col(ORDER_KEY),
    }

    // **A secret one of Amenbo's own features holds**, at one layer (`AMB-D-884`): the connection a
    // notification target sends through (`AMB-D-885`), the keys the Viewer's server is reached and sealed
    // with (`AMB-D-886`). Before this there was nowhere in the body for one to live — `config.json` says
    // of itself that it holds no secrets, and the three features that needed one were plugins then, keeping
    // theirs in a table of the mechanism's. That table went with it; this one took over what it was for.
    //
    // **A whole table, so the exclusion cannot rot.** Keeping the secrets beside the ordinary values and
    // filtering "the rows whose field is secret" would put the judgement on every path that ever reads a
    // setting — and the next path added would be written by someone who did not know to ask. A table left
    // out of `export`'s walk is left out whether or not anyone remembers it exists.
    // Keeping a credential beside the ordinary settings and filtering "the rows that are secret" would put
    // the judgement on every path that ever reads a setting, and the next path would be written by someone
    // who did not know to ask. This table is named in `crate::export::WITHHELD_ON_THE_WAY_OUT`, so no road
    // out walks it — most sharply the sync snapshot, which would otherwise carry the Viewer's
    // `encryption_key` to the very server that key seals. `backup`/`restore` carry it, copying the file
    // whole: that road leads back to the same person's machine, and dropping the rows there would mean
    // typing every credential in again.
    //
    // The address is `(project_id, area, owner_id, field_key)`, unique as `secret_address` with the device
    // row's own partial index (`secret_address_device`). **`project_id` is the layer** — a project's id, or
    // NULL for the device row. **`area` is the feature** whose secret it
    // is, closed to the features that hold one. **`owner_id` is the row inside that area** that holds it (a
    // notification target's id), or NULL where the area itself does — the Viewer keeps one set of keys per
    // device with no row under them. No `REFERENCES` can hold `owner_id`: which table it names is `area`'s
    // to say, as `attachment.target_id`'s is `target_type`'s, so a delete op sweeps it by hand.
    secret {
        project_id: fk_opt("project", "CASCADE"),
        area: enum_col("notify", "viewer"),
        owner_id: col(INT_OPT),
        field_key: col(REQ),
        value: col(REQ),
    }

    // **One connection this device can send a notification through, under a name** (`AMB-D-885`). The
    // device's and no project's: a webhook is written here once and every project that wants it selects
    // it (`project_notify_target`), so a URL that changes is one edit. The shape turned down was a device
    // default each project overrides — which gives every field an inherited/overridden state, and puts
    // the answer to "where do this project's notifications go" on two screens.
    //
    // **No credential is on this row.** A Slack target's webhook URL and a mail target's SMTP password
    // are `secret` rows under `(NULL, 'notify', <this id>, <field>)`, the table no road out walks. What
    // stays here is what a screen may draw.
    //
    // `kind` decides which of the columns mean anything: the four mail-mode ones are NULL on a Slack
    // target, which shares this table the way `attachment`'s two modes share theirs. A Slack target has
    // no column of its own at all — its whole connection is the secret.
    //
    // `is_default` marks the one target a newly created project starts out pointing at. Not a tier and
    // not an inherited value: it decides where a project *starts*, after which the project's own
    // selection is the whole answer. At most one row carries it, which `ops::notify` holds by moving the
    // mark rather than raising a second — a `UNIQUE` cannot say "at most one true" and a partial index on
    // a column a create passes through as `0` would fight the field-by-field write.
    //
    // The name is not unique. Two targets may be called the same thing and are told apart on the shelf by
    // their kind and the connection beside it, which is what the row shows anyway; a `UNIQUE` on a
    // required text column would also collide on the `''` a create passes through.
    notify_target {
        kind: enum_col("slack", "mail"),
        name: col(REQ),
        is_default: bool_col,
        smtp_host: col(OPT),
        smtp_port: col(INT_OPT),
        smtp_user: col(OPT),
        mail_from: col(OPT),
    }

    // **One project's notification row** (`AMB-D-885`): whether it notifies, and where its mail goes. The
    // targets it sends through and the events it reports are the two tables below — sets, not columns, so
    // one project reaches a Slack channel and an inbox at once.
    //
    // `enabled` is deliberately not "is a target selected": someone away for a fortnight stops the
    // notifications with one switch and finds the settings still standing afterwards. And it is one switch
    // rather than two steps — a feature of the body runs nobody else's code, so there is no consent for a
    // second switch to be (`AMB-D-434`).
    //
    // `mail_to` is the project's and not the target's because it answers *who is told*, while the target
    // answers what carries it — the one place `AMB-D-434`'s ban on the same setting in two tiers does not
    // bite, there being no second copy of it anywhere.
    //
    // One row per project (`UNIQUE (project_id)`), and CASCADE because this is Amenbo's own setting *about*
    // the project, with nothing to tell when the project it is about goes.
    project_notify {
        project_id: fk("project", "CASCADE"),
        enabled: bool_col,
        mail_to: col(REQ),
    } => "UNIQUE (project_id)"

    // **A target this project's notifications are carried by** (`AMB-D-885`) — one row per
    // `(project, target)`. What makes Slack and mail one feature is exactly this: a project answers
    // "where" with as many targets as it likes, which the per-carrier shape could not write.
    //
    // It names the project rather than the `project_notify` row, as `project_notify_event` does: all three
    // hang off the project, so one CASCADE takes all three and no order between them has to be remembered.
    //
    // **`target_id` is `RESTRICT`, and that is the point.** Deleting a target a project still uses is
    // stopped until the op has cleared these rows — and the op is where the count the screen asks for
    // ("two projects use this") is read, before anything goes.
    project_notify_target {
        project_id: fk("project", "CASCADE"),
        target_id: fk("notify_target", "RESTRICT"),
    } => "UNIQUE (project_id, target_id)"

    // **An event this project reports** (`AMB-D-885`) — one row per `(project, event)`, naming one of the
    // thirteen in `crate::lifecycle::V1_EVENTS` that say what happened. Six of them are what a
    // project starts with (`AMB-D-714`).
    //
    // `store.changed` is the fourteenth and is not admitted: it says only that *something* moved, which is
    // a signal for a mirror to re-read on and nothing a person can be told. The `CHECK` is a second
    // spelling of a catalog that lives in `crate::lifecycle`, kept honest by a test in this module rather
    // than by everyone remembering — it is here because a column saying which values it admits is what
    // stops a subscription to a name nothing will ever fire.
    //
    // **No rows is an answer, not an unset**: the `project_notify` row's existence is what says the
    // project has been set up, so a project that ticked every box off reports nothing and stays on.
    project_notify_event {
        project_id: fk("project", "CASCADE"),
        event: enum_col(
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
        ),
    } => "UNIQUE (project_id, event)"

    // ───────────────────────── automation: what is built ─────────────────────────
    //
    // Twelve tables for the definition and five for the run, and the line between them is that a run
    // never reads a definition being written once it has started: it points at the saved version it was
    // launched on (`automation_run.automation_version`), which is never written on, so editing an
    // automation cannot change what a run already under way is doing. The definition half is built through `crate::ops::automation`, and the run is opened by
    // `crate::ops::automation_run`, which writes the first two of the five; the three a step execution
    // is written in are `crate::ops::automation_step`'s, as each step of a run is opened and reports.
    //
    // **Three layers, and each word names exactly one of them** (`AMB-D-949`). An automation places
    // actions; an action holds steps; one step is one terminal. It stops there — an action places no
    // action — so "step" never means "a call of something else".
    //
    // **Four tables are polymorphic.** A step and a library action both declare the ways out of
    // themselves (`automation_exit`) and what goes in and out of them (`automation_port`). An action
    // and a placement of it are the two halves of a setting (`automation_cfg`): declared on the one,
    // answered on the other. And the picture — `automation_edge` with `automation_wire` — is drawn
    // twice over: on an automation, where the boxes are placements, and inside an action, where they
    // are steps. No `REFERENCES` can branch on a sibling column, so the ops sweep those rows by hand,
    // as they do `attachment`'s.

    // **A unit worth using twice** — the library. `project_id` NULL is one held by the device rather
    // than by a project, which is a shape `secret` already has here.
    //
    // It is a picture in its own right: the `automation_action_step` rows hang off it, the edges
    // and wires between them are drawn on it, and `entry_step_id` is the step a placement of it
    // opens first. Nullable because an action under construction has no entry yet, and `RESTRICT`
    // because deleting the step it starts at is a thing the op has to be told to do.
    //
    // It names no agent and no model: who is asked to carry a prompt out is chosen where it is placed,
    // step by step, so the same action can be run by different agents in two automations (the columns
    // are on `automation_placement_step`).
    //
    // `note` is what the action is for, written for whoever builds with it. It is drawn on the build
    // screen and never prepended to a launch — `automation.notes`' twin one layer down.
    automation_action {
        project_id: fk_opt("project", "RESTRICT"),
        name: col(REQ),
        note: col(REQ),
        entry_step_id: fk_opt("automation_action_step", "RESTRICT"),
        // The key of the built-in this action stands for (`AMB-D-964`), or NULL for one a person wrote.
        // A built-in's rows are written from Amenbo's own definition (`crate::ops::automation_builtin`)
        // and never edited: the ways out and the outputs they declare have to be the ones the code
        // leaves by.
        builtin: col(OPT),
        // The axis a built-in that splits by one splits by (`AMB-D-972`), or NULL for every other
        // action. Its ways out are that axis's values, so there is one such action per axis rather than
        // one per key. An axis deleted from under it leaves it with none, and carrying it out then falls
        // over rather than guess.
        builtin_dimension_id: fk_opt("dimension", "SET NULL"),
        // The version of the built-in's definition the rows were written from (`AMB-D-1000`), or NULL
        // for an action a person wrote. One action per version: a placement points at the one it was
        // placed with, and a newer definition is written beside it rather than over it.
        builtin_version: col(INT_OPT),
        // Still being written (`AMB-D-1005`): made on the spot where it was placed, and neither finished
        // nor given up yet. The launch check refuses an automation standing on one. An action written
        // before this column was declared was never one.
        draft: bool_col,
        // Whether one run at a time may be inside this action: a run reaching it while another run is
        // inside it waits. It is part of a saved version (`automation_action_version.one_at_a_time`),
        // so a placement goes by the answer of the version it stands on. Off for an action written
        // before this column was declared.
        one_at_a_time: bool_col,
        order_key: col(ORDER_KEY),
    }

    // **One automation** — the actions placed on it and what runs after what. What a step is told
    // before its own prompt is Amenbo's own and is written in the build (`crate::agents::preamble`),
    // so no column here carries it.
    //
    // A run starts where each role's round starts (`automation_role.entry_placement_id`), and from there
    // the edges are walked: the place a placement sits in the picture and the number it is drawn with
    // both fall out of that walk, never out of `order_key`, which records only the order things were
    // added in.
    automation {
        project_id: fk("project", "RESTRICT"),
        name: col(REQ),
        notes: col(REQ),
        archived: bool_col,
        // Where a round that fails is filed: `human` for a person, `role` for the role
        // `failures_to_role_id` names. NULL while nobody has said, which the launch check refuses. Like
        // `archived`, not part of a saved version.
        failures_to_kind: enum_opt("human", "role"),
        // The role a failed round is filed to, one of this automation's own — set only beside `role`.
        // `RESTRICT`, so a role that goes lets go of it first (`ops::automation`).
        failures_to_role_id: fk_opt("automation_role", "RESTRICT"),
        // A definition from before automations had roles, kept only to be written out: never launched,
        // its definition never edited. Set by the upgrade on every automation already there, never by a
        // write. Like `archived`, not part of a saved version.
        export_only: bool_col,
        // A person stopped this automation: no run of it starts, its triggers file nothing, and a run of
        // it that finishes a round pauses rather than starting the next. Like `archived`, not part of a
        // saved version.
        stopped: bool_col,
        // The most runs of the automation that go at once, across its roles (`AMB-D-1145`). NULL is no
        // limit. Unlike `archived`, part of a saved version, as the roles' headcounts are. Its range is
        // checked where it is written (`ops::automation`), not here, as the headcount's is.
        run_limit: col(INT_OPT),
        // Whether the roles are ranked (`automation_role.priority`, `AMB-D-1267`): the role ranked higher
        // takes the next seat where the run limit holds them back. 0 is the longest waiting first. Set
        // apart from `run_limit`. Part of a saved version, as `run_limit` is.
        prioritized: bool_col,
        order_key: col(ORDER_KEY),
    }

    // **One action, placed on one automation.** It carries no prompt and no way out of its own —
    // those are the action's. What is this row's is which action stands here and, through
    // `automation_cfg`, `automation_placement_step` and the wires and edges drawn onto it, the
    // answers, the agents and the joins that belong to this spot rather than to the library. The same action placed twice gives two rows, which is
    // what lets one prompt be run twice in one automation under two different answers.
    automation_placement {
        automation_id: fk("automation", "RESTRICT"),
        action_id: fk("automation_action", "RESTRICT"),
        // The saved version of the action this placement stands on (`automation_action_version.version`),
        // or NULL. A built-in's is NULL, because its `action_id` already names one version
        // (`AMB-D-1000`); so is one on an action nobody has saved yet. A placement keeps the version it
        // was put down with until it is moved onto another.
        version: col(INT_OPT),
        order_key: col(ORDER_KEY),
    }

    // **One step of one action**, and one terminal when it is opened. Its `prompt` is its own: an
    // action holds the prompts rather than being one.
    //
    // It names no agent and no model. What a step is asked to do is the action's to say, and who is
    // asked to do it is the automation's: those change for different reasons, and the same action
    // placed on two projects' automations may be run by two different models there
    // (`automation_placement_step`, `AMB-D-960`).
    //
    // The six flags' product defaults are **not** the `0` in their declarations — that is the
    // not-yet-written sentinel every required column carries, and the create writes the real answer
    // over it. A step waits for a person only if it says so (`interactive`), keeps its report to the
    // run unless asked to carry it onto the task (`report_to_task`), and is handed the run's story so
    // far and the task it is on — its notes, the decisions linked to it and its comments, each on a
    // switch of its own — unless told not to be (`show_history`, `show_notes`, `show_decisions` and
    // `show_comments`, which start on).
    //
    // `work_dir_ref` names the setting or the input the folder is taken from — a name, not a path, so
    // the answer is given once where the action is placed rather than baked into every step.
    automation_action_step {
        action_id: fk("automation_action", "RESTRICT"),
        name: col(REQ),
        prompt: col(REQ),
        // The key of the built-in this step is (`AMB-D-964`), or NULL for a step an agent carries out.
        // A built-in step opens no terminal: Amenbo carries it out where the step is opened. Its ways
        // out and ports are written from the definition and cannot be edited.
        builtin: col(OPT),
        // The program a script step starts, by its full path, or NULL for a step that is not one
        // (`AMB-D-1016`). A script step is neither an agent's nor a built-in. Its arguments are a JSON
        // array of strings, each handed to the program as it is with no shell in between, and its
        // timeout is in minutes; both are left at '' and NULL on a step that is not a script.
        script_program: col(OPT),
        script_args: col(REQ),
        script_timeout_minutes: col(INT_OPT),
        interactive: bool_col,
        work_dir_ref: col(OPT),
        report_to_task: bool_col,
        show_history: bool_col,
        show_notes: bool_col,
        show_decisions: bool_col,
        show_comments: bool_col,
        // How long the step is expected to take, in minutes, or NULL for the default
        // (`model::DEFAULT_EXPECTED_MINUTES`). It stops nothing: it is what the step is measured
        // against before it is taken to have stalled.
        expected_minutes: col(INT_OPT),
        // Whether the step is run in a clean room (`AMB-D-1227`): an agent step shut in a folder of its
        // own with only what it is handed. Never on a built-in or a script step.
        clean_room: bool_col,
        order_key: col(ORDER_KEY),
    }

    // **Who carries one step out at one placement** — the agent, and the model where one is named
    // (`AMB-D-960`). Chosen where the action is placed, one row per step of it, because an action
    // holds several steps and one answer for the placement could not decide them all.
    //
    // A row is written when somebody chooses, the way a placement's answer to a setting is: a step
    // with no row here has nobody chosen, and the launch check refuses a run that would open it.
    // `model` NULL leaves the agent's own default. One row per pair, which is the constraint.
    automation_placement_step {
        placement_id: fk("automation_placement", "RESTRICT"),
        // A plain id, not a key: a placement points at a saved version of its action, which keeps the
        // step's id (`AMB-D-961`), so the choice stays when the step is deleted from the action; and a
        // run under way still matches the steps it reads to the step by this id after the step is gone.
        step_id: col(KEY_REF),
        agent: col(REQ),
        model: col(OPT),
    } => "UNIQUE (placement_id, step_id)"

    // **One role defined in an automation** — the name and the icon a person knows it by, the way it
    // works, and the agent and model its steps fall back to. It is not the task's assignee (`human` or
    // `ai`): the two are kept apart.
    //
    // The way it works is where its round starts, `entry_placement_id`, a placement of the same
    // automation. It is `RESTRICT`, as the automation's own entry is, so taking a placement off drops
    // the reference first. NULL while it is still being built.
    //
    // `agent` and `model` are defaults only: the choice made for a step where its action is placed
    // (`automation_placement_step`) comes first, then this, then Amenbo's own default agent. `model` is
    // named only beside an agent. `icon` is the name the GUI draws it by, NULL for none chosen.
    // `order_key` is the order the roles are defined in. No name is held unique: a role is pointed at
    // by its id.
    //
    // `headcount` is how many are in the role — how many of its tasks may be under way at once — 1
    // until somebody changes it. Its range (`model::MAX_ROLE_HEADCOUNT`) is checked by the ops, not by
    // a `CHECK`. A saved version keeps it with the role.
    //
    // `take_order` is the order the role takes its tasks in — `priority` (and the oldest first within
    // one priority), `due`, `created` or `order` (the task's own `order_key`) — `priority` until
    // somebody changes it. Which words are taken is held by `model::TakeOrder`, not by a `CHECK`. A
    // saved version keeps it with the role.
    //
    // `starts_by` is how the role's round starts — `task` (a task of the role turning up, at the
    // built-in that takes a task) or `trigger` (a trigger aimed at the role, with no task filed) — `task`
    // until somebody changes it. Which words are taken is held by `model::RoleStart`, not by a `CHECK`.
    // A saved version keeps it with the role.
    automation_role {
        automation_id: fk("automation", "RESTRICT"),
        name: col(REQ),
        icon: col(OPT),
        entry_placement_id: fk_opt("automation_placement", "RESTRICT"),
        agent: col(OPT),
        model: col(OPT),
        order_key: col(ORDER_KEY),
        headcount: col(HEADCOUNT),
        take_order: col(TAKE_ORDER),
        starts_by: col(ROLE_START),
        // Its place in the ranking of the automation's roles (`automation.prioritized`), 1 the top.
        // Either every role of one automation has one, 1 to how many there are with none shared, or none
        // has (NULL), until the ranking is first turned on. That rule is held where it is written
        // (`ops::automation`), not here. Apart from `order_key` (`AMB-D-1266`). A saved version keeps it
        // with the role.
        priority: col(INT_OPT),
    }

    // **One trigger of an automation**: what files a task on its own and starts a run with it, in three
    // parts — when to file one, what the task says, and the run, which is the automation's. An
    // automation holds any number, in `order_key` order, and each is asked on its own: one filing a task
    // moves only its own `next_at` and `last_filed_at`. One not `enabled` is not asked. Like
    // `automation.archived`, none of it is part of a saved version, nor of the automation's export.
    //
    // When to file one: `every` is every `every_minutes` minutes; `idle` is whenever the automation has
    // no run under way; `tasks` is whenever the condition below holds; `script` is whenever the script
    // below says to. The last three leave `every_minutes` NULL.
    automation_trigger {
        automation_id: fk("automation", "RESTRICT"),
        enabled: bool_col,
        // What it is called, as the timeline of a task it filed names it ('' for blank), and the role
        // that task is worked under, one of the same automation's own — NULL for none. `RESTRICT`, so a
        // role that goes lets go of it first (`ops::automation`).
        name: col(REQ),
        role_id: fk_opt("automation_role", "RESTRICT"),
        when_kind: enum_col("every", "idle", "tasks", "script"),
        every_minutes: col(INT_OPT),
        // The tasks it looks at first, on top of the when: it files one only while fewer than
        // `condition_below` tasks of the automation's project match `condition_filter` (what
        // `task list --filter` takes). Both NULL is no condition; a `tasks` always has one.
        condition_filter: col(OPT),
        condition_below: col(INT_OPT),
        // The program it asks first, on top of the when and the condition, as a script step's is written
        // (`AMB-D-1016`): it files one only where the program says so in its output.json. NULL in
        // `script_program` is no script, and then the arguments are '' and the timeout NULL; a `script`
        // always has one.
        script_program: col(OPT),
        script_args: col(REQ),
        script_timeout_minutes: col(INT_OPT),
        // What it hands on: `fixed` is the title, notes, data, files and key written here; `file` is what the
        // file at `task_path` says when it starts a run; `script` is what the program in `task_script_*`
        // writes then, as a script step's is written; `asked` is what the program in `script_*` writes
        // beside its say that a run is to start, so it needs no column of its own. Each leaves the others'
        // columns NULL (the program's arguments '').
        task_kind: enum_col("fixed", "file", "script", "asked"),
        task_title: col(OPT),
        task_notes: col(OPT),
        task_path: col(OPT),
        task_script_program: col(OPT),
        task_script_args: col(REQ),
        task_script_timeout_minutes: col(INT_OPT),
        // When it is next asked whether to file one. Moved on only when it does — or, for an
        // `every`, when its script says no or, where it has none, when someone skips its next time.
        next_at: ts,
        // When it last filed one, NULL until it has.
        last_filed_at: ts_opt,
        order_key: col(ORDER_KEY),
        // The role the tasks its condition counts are worked under, one of the same automation's own —
        // NULL to count them whatever their role, and always NULL where there is no condition.
        // `RESTRICT`, as `role_id` is, so a role that goes lets go of it first (`ops::automation`).
        condition_role_id: fk_opt("automation_role", "RESTRICT"),
        // What a `fixed` hands on beside its title and notes: data as JSON text (at most 64 KiB), and the
        // full paths of its files as a JSON array of strings, read afresh each time it starts a run. NULL
        // for none, and always NULL for a `file` or a `script`.
        task_data: col(OPT),
        task_files: col(OPT),
        // The key a `fixed` hands on (`AMB-D-1261`): aimed at a role started by a trigger, it writes no
        // pending start while a run of the role with the same key is under way or a pending start of the
        // role with the same key is left. NULL for none, and always NULL for a `file` or a `script`.
        task_key: col(OPT),
        // The priority of the task it files, NULL for none — only where it files a task, aimed at a role
        // started by a task or at no role. Its classification is `automation_trigger_value`.
        task_priority: enum_opt("high", "medium", "low"),
        // The last time it was to start a run and could not (`AMB-D-1136`), and why, as JSON — the code
        // naming the sentence, the English, the values and the parts (`model::Refused`). Both NULL where
        // it has not failed since it last started or its script last said no; either clears both.
        refused_at: ts_opt,
        refused_why: col(OPT),
        // When a look last found it would have started but for the triggers held (`AMB-D-1275`,
        // `automation_trigger_hold`). It counts as met while a hold holds only where it is at or after the
        // hold's `held_at`, so a hold begun again counts afresh. NULL where no look has found so; a start
        // clears it.
        met_while_held_at: ts_opt,
        // The folder the task it files is worked in (`AMB-D-1284`) — a `binding_project_dir` row of its
        // project's by its `id`, NULL for none chosen, and only where it files a task. No `REFERENCES`,
        // for the reason `task.at_binding_id` has none.
        at_binding_id: col(INT_OPT),
    }

    // **The classification a failed round's task is filed with**: one value per axis, each one of the
    // automation's project's own. The failed round's task carries these and nothing copied from the task
    // the round worked. An axis the project requires with no row here holds the save and the launch
    // (`ops::automation_run::check`). Like `automation.archived`, not part of a saved version, nor of the
    // automation's export. `dimension_id` is denormalised, as `task_dimension_value`'s is, so one row
    // per axis is held by the constraint below. Removing a value takes its rows with it, or moves them
    // where the value's tasks move (`ops::dimension::value_delete`).
    automation_failure_value {
        automation_id: fk("automation", "RESTRICT"),
        dimension_id: fk("dimension", "RESTRICT"),
        value_id: fk("dimension_value", "RESTRICT"),
    } => "UNIQUE (automation_id, dimension_id)"

    // **The classification of the task a trigger files**: one value per axis, each one of the trigger's
    // automation's project's own, written where the trigger is (`ops::automation::trigger_set`). An axis
    // the project requires with no row here holds the trigger's save, and its start where the axis became
    // required after (`ops::automation_run::fire`). Like the trigger, not part of a saved version, nor of
    // the automation's export. `dimension_id` is denormalised, as `automation_failure_value`'s is, so one
    // row per axis is held by the constraint below. Removing a value takes its rows with it, or moves them
    // where the value's tasks move (`ops::dimension::value_delete`).
    automation_trigger_value {
        trigger_id: fk("automation_trigger", "RESTRICT"),
        dimension_id: fk("dimension", "RESTRICT"),
        value_id: fk("dimension_value", "RESTRICT"),
    } => "UNIQUE (trigger_id, dimension_id)"

    // **A setting, declared by an action and answered where it is placed.** The action's row is the
    // declaration alone, so its `value` is NULL; each placement of that action carries a row of its
    // own under the same `name`, and that is where the answer written while building sits. A step
    // declares none — it reaches one by the name the action gave it (`work_dir_ref`, and a prompt
    // that names it).
    //
    // `kind` decides what the build screen draws for it, and the five are a closed set that does not
    // overlap `automation_port.kind`: a setting is written once while building and does not move
    // while the run goes, which is the whole reason it is not a port.
    //
    // `options` and `value` are JSON, because a task filter and a choice list are not one scalar. The
    // `''` both default to is the not-yet-written sentinel, not an empty document.
    automation_cfg {
        owner_kind: enum_col("action", "placement"),
        // Polymorphic — `owner_kind` says which table, and no `REFERENCES` can branch on it.
        owner_id: col(KEY_REF),
        name: col(REQ),
        kind: enum_col("taskfilter", "folder", "choice", "number", "text"),
        required: bool_col,
        options: col(OPT),
        value: col(OPT),
        order_key: col(ORDER_KEY),
    }

    // **A way out of a step or an action**, named by the person who built it: a review step has one
    // way out for "nothing to fix" and another for "something to fix", and which of them the agent
    // took is the whole condition the next box is chosen by. An action declares the ways out a
    // placement of it is left by; a step declares the ways out it ends on inside that action. Every
    // owner is born with the done way out, and every way out has a name (v76 declared it NOT NULL).
    automation_exit {
        owner_kind: enum_col("step", "action"),
        owner_id: col(KEY_REF),
        name: col(REQ),
        order_key: col(ORDER_KEY),
    }

    // **What a step or an action takes in, and what a way out of it hands on.** One table for both,
    // told apart by `direction`: an `in` hangs on the step or the action, an `out` hangs on the exit,
    // which is why `owner_kind` admits all three.
    //
    // `kind` is what the thing carried *is*. `task_take` is the one that decides the run's subject —
    // the task it comes out holding is the task the run is about from there on — and `task_make` is a
    // task the step raised.
    automation_port {
        owner_kind: enum_col("step", "action", "exit"),
        owner_id: col(KEY_REF),
        direction: enum_col("in", "out"),
        name: col(REQ),
        kind: enum_col("value", "file", "task_take", "task_make"),
        required: bool_col,
        order_key: col(ORDER_KEY),
        // Where the file an output carries is put back, relative to the step's working folder, and
        // the extension the file is named with. A file output's alone (`kind = 'file'`, `direction =
        // 'out'`); NULL on every other port, and on a file output that says nothing, whose file stays
        // where the step wrote it and is named `.md`.
        place_at: col(OPT),
        ext: col(OPT),
        // What Amenbo fills the output with when the step fell over (`AMB-D-1234`): the three outputs
        // every error way out carries, and only those. NULL on every port a person declared.
        fills: enum_opt("kind", "reason", "time"),
        // Where the port's file is put inside a clean room's temporary folder, relative to it
        // (`AMB-D-1240`). An input of a clean-room step, or a file output of one of its ways out, alone;
        // NULL on every other port, and on a row written before v162.
        room_path: col(OPT),
        // The file of the clean room a file output rewrites in place (`AMB-D-1245`): an input of the same
        // step carrying a file (`input`, keying `automation_port`) or a file the step is handed (`file`,
        // keying `automation_step_file`). Both or neither: NULL on every other port, and on a row written
        // before v165. Such an output says no `room_path` of its own.
        rewrites_kind: enum_opt("input", "file"),
        rewrites_id: col(KEY_REF_OPT),
    }

    // **A file a step is handed to read**, one file to a row: its name, and where it is, relative to
    // the step's working folder. No glob and no folder: each file is named one by one. A step is
    // stopped where a file it reads is not there. The name is what the step's prompt reads it by, unique
    // within the step.
    //
    // `step_id` is a plain key, as `automation_placement_step.step_id` is: deleting a step sweeps these
    // by hand, and a saved version keeps each row under its own id (`automation_action_version.files`).
    automation_step_file {
        step_id: col(KEY_REF),
        name: col(REQ),
        path: col(REQ),
        // Where the file is put inside a clean room's temporary folder, as `automation_port.room_path`
        // is. A clean-room step's file alone; NULL on every other, and on a row written before v162.
        room_path: col(OPT),
        order_key: col(ORDER_KEY),
    }

    // **An MCP server a clean-room step is handed**, one server to a row: the name the agent's tools are
    // named under, unique within the step, the program it is started as over stdio and that program's
    // arguments, and the tools the agent is let use. `args` and `tools` are JSON arrays of strings, `[]`
    // where there are none; no tools written lets the agent use every tool the server has. Only a step
    // with `clean_room` declares one.
    //
    // `step_id` is a plain key, as `automation_step_file.step_id` is: deleting a step sweeps these by
    // hand, and a saved version keeps each row under its own id (`automation_action_version.mcp`).
    automation_step_mcp {
        step_id: col(KEY_REF),
        name: col(REQ),
        command: col(REQ),
        args: col(REQ),
        tools: col(REQ),
        order_key: col(ORDER_KEY),
    }

    // **What happens after a way out is taken.** The edge carries no condition of its own: the exit
    // *is* the condition.
    //
    // `owner_kind` is which picture the line is drawn on, and it decides what `from_id` and `to_id`
    // name: an automation's boxes are placements, an action's are steps. The two live in one table
    // because they are one thing — a line from a way out to what follows it — which keeps reading a
    // picture one piece of code instead of two that drift apart.
    //
    // `exit_id` is the `automation_exit` row the line hangs on — a key, not a name, so renaming a way
    // out leaves every line on it standing (`AMB-D-961`). On an automation's picture it is a way out
    // of the action the placement stands on; on an action's, a way out of the step. A box with no
    // line on its error way out (`'*'`) stops the run rather than guessing, which is what
    // `ends = 'halt'` says — and `'go'` moves to `to_id`, while `'done'` closes the run.
    //
    // `'exit'` is an action's picture's alone, and it is the line that joins what an action declares
    // to what is inside it: the inner step ends and the run leaves the action by the way out
    // `exit_to_id` keys, which is the way out the placement standing on that action is then read by.
    // No other `ends` reads the column, and it is NULL for them.
    //
    // `max_times` is how often this edge may be taken **for one task**: the count is kept per
    // `automation_run_task` row and starts again at the next task, so a loop that goes back to fix
    // something cannot spin forever on the same one. NULL is no limit, which is the right answer for
    // an edge into a box that takes a fresh task. Only an edge that goes back is counted
    // (`ops::automation::lines_back`); an edge going down carries the standing limit uncounted.
    automation_edge {
        owner_kind: enum_col("automation", "action"),
        // Polymorphic, all three of them — see `automation_cfg`'s note.
        owner_id: col(KEY_REF),
        from_id: col(KEY_REF),
        exit_id: col(KEY_REF),
        to_id: col(KEY_REF_OPT),
        ends: enum_col("go", "done", "halt", "exit"),
        exit_to_id: col(KEY_REF_OPT),
        max_times: col(INT_OPT),
        order_key: col(ORDER_KEY),
    }

    // **What is handed from one box to the next**, on either of the two pictures `automation_edge` is
    // drawn on. The way out it leaves by and the ports at either end are keyed (`from_exit_id`,
    // `from_port_id`, `to_port_id`, `AMB-D-961`), so renaming a way out or a port leaves the wire on
    // it. One action placed twice on an automation gives two placements declaring the same port rows,
    // so the box ids are what say which of them is meant. `from_exit_id` is NULL where the wire starts
    // at the action itself, whose inputs hang on no way out.
    //
    // On an action's picture either end may be `0` — the action itself, which no step's id can be
    // (`crate::model::ACTION_BOUNDARY`). That is how what the action declares reaches what is inside
    // it: out of the boundary comes an input the action declares, into it goes an output declared on
    // the way out of the action that the wire's source returns to.
    automation_wire {
        owner_kind: enum_col("automation", "action"),
        owner_id: col(KEY_REF),
        from_id: col(KEY_REF),
        from_exit_id: col(KEY_REF_OPT),
        from_port_id: col(KEY_REF),
        to_id: col(KEY_REF),
        to_port_id: col(KEY_REF),
    }

    // **One saved version of an action a person wrote** — what was inside the action at the moment it
    // was saved, copied whole and never rewritten. The tables above are the action as it is being
    // written; this is what a placement stands on (`automation_placement.version`), so writing on in the
    // action changes no automation until a placement is moved onto a newer version.
    //
    // `version` counts up from 1 within one action. A built-in has no rows here: its versions are
    // actions of their own (`AMB-D-1000`).
    //
    // The JSON columns hold the rows as they stood — the steps, the ways out of the action and of
    // each step, the inputs and the outputs on those ways out, the action's settings, and the edges and
    // wires drawn inside it — each the row's own record, under its own id. Ids are never reused
    // (`AUTOINCREMENT`), so an edge or a wire in the copy keys its way out and its ports exactly as the
    // row did (`AMB-D-961`), and a row deleted from the action afterwards still means the same thing
    // here. `entry_step_id` is the step the copy opens first, a key into `steps` rather than a reference
    // to a step that may since have gone.
    automation_action_version {
        action_id: fk("automation_action", "RESTRICT"),
        version: col(COUNT),
        entry_step_id: col(KEY_REF_OPT),
        steps: col(REQ),
        exits: col(REQ),
        ports: col(REQ),
        cfgs: col(REQ),
        edges: col(REQ),
        wires: col(REQ),
        // `automation_action.one_at_a_time` as it stood when this version was saved.
        one_at_a_time: bool_col,
        // The files each step is handed to read (`automation_step_file`), held as the columns above hold
        // their rows. A version saved before steps were handed files holds `[]`.
        files: col(REQ),
        // The MCP servers each clean-room step is handed (`automation_step_mcp`), held the same way. A
        // version saved before steps were handed servers holds `[]`.
        mcp: col(REQ),
    } => "UNIQUE (action_id, version)"

    // **One saved version of an automation** — its picture at the moment it was saved, copied whole and
    // never rewritten. The tables above are the automation as it is being written; a run reads one of
    // these and names which (`automation_run.automation_version`).
    //
    // `version` counts up from 1 within one automation.
    //
    // The six JSON columns hold the rows as they stood — the placements, the answers written for each
    // placement's settings, the agents chosen for each placement's steps, the edges and wires drawn
    // on the automation, and the roles defined in it — each the row's own record, under its own id,
    // for the reason `automation_action_version`'s are (`AMB-D-961`). A placement in the copy keeps the
    // version of its action it stood on.
    automation_version {
        automation_id: fk("automation", "RESTRICT"),
        version: col(COUNT),
        placements: col(REQ),
        cfgs: col(REQ),
        placement_steps: col(REQ),
        edges: col(REQ),
        wires: col(REQ),
        // `[]` on a version saved before roles existed (v102).
        roles: col(REQ),
        // `automation.run_limit` as it stood when the version was saved. NULL is no limit, and is what a
        // version saved before v144 holds.
        run_limit: col(INT_OPT),
        // `automation.prioritized` as it stood when the version was saved. 0 on a version saved before
        // v170.
        prioritized: bool_col,
    } => "UNIQUE (automation_id, version)"

    // ───────────────────────── automation: what ran ─────────────────────────

    // **One launch of one automation.**
    //
    // `pause_requested` is the gap between the button and the pause: an action is under way and is
    // not cut in half, so the request is recorded and the run reaches `paused` when that action ends.
    //
    // `pause_before_next_task` is the same gap, one task wide: the run reaches `paused` where it next
    // comes to the built-in that takes a task, without taking one (`AMB-D-1009`).
    //
    // `pause_kind` is which of those two a paused run stopped at, kept because reaching `paused`
    // clears both requests and the two are picked up again differently (`AMB-D-1015`). Set only while
    // `status = 'paused'`.
    //
    // `stopped_reason` is why it failed, and it is stored because it cannot be derived: the records
    // show a crash (that step execution is left `failed`) and say nothing about a loop that ran out
    // of turns, an agent that was not there, or an input nothing filled. Set only while
    // `status = 'failed'` (`AMB-D-955`).
    //
    // **One launch of an automation** — the runs it starts side by side, taken as one. A person
    // launches once, and the launch keeps up to the headcount of the automation's roles going while
    // there are tasks to take — the headcount it holds for each role (`automation_launch_role`); a run
    // a trigger starts, or one started once a task turns up, joins the launch standing. Pausing and
    // stopping a launch act on each of its runs. An automation has at most one launch that is not
    // `ended`.
    //
    // `started_by_kind` is who pressed launch, NULL for one a trigger or a task turning up opened.
    // `ended_at` is set with `status = 'ended'` and only then.
    automation_launch {
        automation_id: fk("automation", "RESTRICT"),
        project_id: fk("project", "RESTRICT"),
        status: enum_col("running", "paused", "ended"),
        started_by_kind: actor_kind,
        ended_at: ts_opt,
        // The most runs that go at once in this launch, across its roles — copied from the newest saved
        // version when the launch opened, and changed on the launch alone from then on, as
        // `automation_launch_role.headcount` is. NULL is no limit. Its range is checked where it is
        // written, not here.
        run_limit: col(INT_OPT),
        // Whether its roles are ranked (`automation_launch_role.priority`, `AMB-D-1267`) — copied from the
        // newest saved version when the launch opened, and changed on the launch alone from then on, as
        // `run_limit` is.
        prioritized: bool_col,
    }

    // **How many are in one role for one launch** — the role's headcount copied from the newest saved
    // version when the launch opened, and changed on the launch alone from then on. A saved headcount
    // takes hold from the next launch; the definition is left as it is, and once the launch ends the
    // next one copies the definition again. A role the launch holds no row for (one saved after it
    // opened) sits in as many seats as its definition says.
    //
    // `role_id` is a plain id with no constraint behind it, as `automation_run_step.step_id` is: a saved
    // version names its roles by id, and the launch keeps the row whether or not the role is still in the
    // draft. The rows go with their launch.
    //
    // `held` is a role a person stopped taking tasks for this launch: its runs finish the task they are
    // on and take no new one, and its free seats stay empty until it is taken up again. Apart from the
    // headcount, which stays as it was.
    automation_launch_role {
        launch_id: fk("automation_launch", "RESTRICT"),
        role_id: col(KEY_REF),
        headcount: col(HEADCOUNT),
        held: bool_col,
        // Its place in the launch's ranking of the roles (`automation_launch.prioritized`), 1 the top —
        // copied from `automation_role.priority` when the launch opened, and changed on the launch alone
        // from then on. Either every row of a launch has one, none shared, or none has (NULL). That rule
        // is held where it is written (`ops::automation_run`), not here. Kept while the ranking is off.
        priority: col(INT_OPT),
    } => "UNIQUE (launch_id, role_id)"

    // **One pending start of a role started by a trigger** (`AMB-D-1259`) — one row each time a trigger
    // aimed at the role says to start, written whether or not a seat is free or the run limit is
    // reached, and taken by a round of a run in one of the role's seats. Waiting is counted from
    // `created_at` (`AMB-D-1260`).
    //
    // What the trigger handed on is kept here until a round takes it (`AMB-D-1264`): the title, notes
    // and data (JSON, at most 64 KiB) — each NULL where it handed none — and the key (`AMB-D-1261`).
    // Its files are attached to the row (`attachment.target_type = 'automation_pending_start'`). The
    // role's and the trigger's names are kept as they were then ('' for blank).
    //
    // `role_id` is `RESTRICT`: the rows go with the role, and with the automation, and when the role
    // comes to start by a task (`ops::automation`). `trigger_id` is `SET NULL`, as
    // `automation_run.trigger_id` is, so taking a trigger out leaves what it handed on waiting.
    //
    // `run_id` is the run whose round took it, NULL while it waits: the round holds it until it is over,
    // and lets it go where it goes on or ends. Where the round fails it waits again, `run_id` NULL, and
    // `incident_task_id` names the task the failure was filed as: no round takes it until that task is
    // closed (`AMB-D-1263`). Both `SET NULL`, so a run or a task deleted leaves it waiting (v169).
    automation_pending_start {
        automation_id: fk("automation", "RESTRICT"),
        role_id: fk("automation_role", "RESTRICT"),
        role_name: col(REQ),
        trigger_id: fk_opt("automation_trigger", "SET NULL"),
        trigger_name: col(REQ),
        key: col(OPT),
        title: col(OPT),
        notes: col(OPT),
        data: col(OPT),
        run_id: fk_opt("automation_run", "SET NULL"),
        incident_task_id: fk_opt("task", "SET NULL"),
    }

    // **The triggers held, of every project or of one** (`AMB-D-1275`) — while a row holds, no trigger
    // it covers starts. `project_id` is the project, NULL for every project; one row each at most, held
    // by `automation_trigger_hold_scope`. `until` is when it stops holding, NULL for until somebody
    // resumes the triggers: a row past it holds nothing and is left where it is until the next hold or
    // resume rewrites or takes it. `held_at` is when the triggers began to be held.
    //
    // `project_id` is `RESTRICT`: the project delete takes the row first (`ops::project`).
    automation_trigger_hold {
        project_id: fk_opt("project", "RESTRICT"),
        held_at: ts,
        until: ts_opt,
        held_by_kind: actor_kind,
    }

    // `acknowledged_at` is when a person said they had seen a failure. Until then the failure stays at
    // the top of the runs tab, because the task it handed back is one nobody is carrying.
    automation_run {
        automation_id: fk("automation", "RESTRICT"),
        project_id: fk("project", "RESTRICT"),
        status: enum_col("running", "paused", "completed", "failed", "canceled"),
        pause_requested: bool_col,
        pause_before_next_task: bool_col,
        pause_kind: enum_opt("end_of_action", "before_next_task"),
        stopped_reason: enum_opt("crashed", "max_times", "no_agent", "no_input", "no_way_on", "halted", "left_task_open", "failed_check"),
        started_by_kind: actor_kind,
        started_at: ts_opt,
        ended_at: ts_opt,
        acknowledged_at: ts_opt,
        // The title, notes and classification of the task a run whose entry files one starts by filing,
        // as JSON — read by that built-in alone (`AMB-D-970`).
        handed_task: col(OPT),
        // Who said they had seen the failure, a person or their AI (`AMB-D-989`). Set with
        // `acknowledged_at` and only then.
        acknowledged_by_kind: actor_kind,
        // What a run failed with `failed_check` did not pass, as the refusal said it. Set with that
        // reason and only then.
        stopped_detail: col(OPT),
        // The launch the run was started in. NULL on a run written before launches were kept (v120
        // gives each run then under way one of its own) and on a test run, which belongs to none.
        launch_id: fk_opt("automation_launch", "RESTRICT"),
        // The role the run is a seat of, set at launch and never changed while it lasts: the run takes
        // only tasks worked under it. NULL for a run of an automation no role of which names where its
        // round starts, and for a run that had ended before v128 gave each one under way the role of its
        // last round. `SET NULL` rather than `RESTRICT`, so taking a role out is not stopped by the runs
        // that sat in it — they are a record of what ran, as `automation_run_task.role_id` is.
        role_id: fk_opt("automation_role", "SET NULL"),
        // What the trigger that started the run handed on, kept with it: the trigger's name as it was
        // then ('' for blank), and the title, notes and data (JSON) it handed — each NULL where it handed
        // none, and all NULL on a run no trigger started. Its files are attached to the run
        // (`attachment.target_type = 'automation_run'`).
        start_trigger: col(OPT),
        start_title: col(OPT),
        start_notes: col(OPT),
        start_data: col(OPT),
        // The trigger that started the run in a role started by a trigger, set at launch. NULL for a run
        // started any other way — a trigger aimed at a role started by a task files a task, and the run
        // is the task's — for one started before v140, and where the trigger has since been taken out
        // (`SET NULL`, for the reason `role_id` is).
        trigger_id: fk_opt("automation_trigger", "SET NULL"),
        // The task filed where a run started by a trigger failed (`AMB-D-1128`): the trigger starts no
        // run until it is closed. `SET NULL` for the reason `automation_run_task.task_id` is.
        incident_task_id: fk_opt("task", "SET NULL"),
        // The key the trigger that started the run handed on (`AMB-D-1137`), kept only where it started
        // the run straight into a role started by a trigger: while this run is running or paused, no
        // other run of that role with the same key is started. NULL for none and on every other run.
        start_key: col(OPT),
        // The saved version of the automation the run reads (`automation_version.version`, `AMB-D-1219`):
        // the newest saved one at launch, moved on only where the run takes up a newer one before its next
        // round. The run copies nothing of it, since a saved version is never written on. NULL on a run
        // that had ended before runs pointed at a version (v154).
        automation_version: col(INT_OPT),
        // Amenbo's own default agent as it stood for the run — the one setting of this machine's a step
        // falls back to, kept on the run so the version reads as it did at launch. Set again where the run
        // takes up a newer version. NULL where none was set, and on a run that had ended before v154.
        default_agent: col(OPT),
    }

    // **One task a run worked on**, in the order it took them — one round of the run, from where its
    // round starts, which takes the task, to the end of the picture: `seq` is 1 for a run that never
    // goes round, and
    // the row is what the per-task edge counts are kept against.
    //
    // `task_id` is empty until a `task_take` port hands one over, so the row exists before it has a
    // subject. It is `SET NULL` for the reason the comment's provenance is: deleting a task is the
    // task's own op, and the record of a run that handled it must neither block that nor vanish with
    // it.
    automation_run_task {
        run_id: fk("automation_run", "RESTRICT"),
        seq: col(COUNT),
        task_id: fk_opt("task", "SET NULL"),
        started_at: ts_opt,
        ended_at: ts_opt,
        // The role the round is worked under — the role the task named when it was taken. NULL for a
        // round of a run whose automation defines no role, for one that has not taken its task yet, and
        // where the role has since been taken out (`SET NULL`, for the reason `task_id` is).
        role_id: fk_opt("automation_role", "SET NULL"),
        // The task filed to whoever the automation sends a failed round to, where this round failed —
        // the round's task waits on it. `SET NULL` for the reason `task_id` is.
        incident_task_id: fk_opt("task", "SET NULL"),
        // The seat the round failed in, counted from 1 among its role's runs under way as it failed —
        // written beside `incident_task_id`, since the order runs left their seats in within one second
        // is not kept anywhere else. NULL for a round that did not fail, one of a run started in no
        // launch, and one that failed before this was written (v133).
        seat: col(INT_OPT),
    }

    // **One task a round filed for another role to work** — the round (`run_task_id`) whose role
    // passed it, the role it was filed under (`to_role_id`) and the task itself. Written where the task
    // is filed (`automation_builtin_make`), so it stands whether or not this run goes on to take it. A
    // round passing more than one task has a row per task, in the order it filed them.
    //
    // The role it was passed from is the round's own (`automation_run_task.role_id`), read from there
    // rather than kept twice. `to_role_id` and `task_id` are `SET NULL` for the reason the round's
    // `task_id` is.
    //
    // `placement_id` is the spot of the picture whose step filed it (`automation_run_step.placement_id`),
    // a plain id for the reason that one is: the record still stands once the placement is taken off.
    // What the build screen reads the title of the task a spot last passed on by. NULL on a row written
    // before this was kept.
    automation_run_pass {
        run_id: fk("automation_run", "RESTRICT"),
        run_task_id: fk("automation_run_task", "RESTRICT"),
        to_role_id: fk_opt("automation_role", "SET NULL"),
        task_id: fk_opt("task", "SET NULL"),
        placement_id: col(KEY_REF_OPT),
    }

    // **One step, run once.** `seq` is the move number within the run, so a step the run comes back
    // to has a row per visit.
    //
    // `run_task_id` is NULL only where a step went looking for a task and found none — every other
    // step of a run is about a task, the first step being the one that takes it.
    //
    // `report` is what the agent said when it finished, kept whole. The story handed to later steps
    // shows its first line only, and the full text is here.
    //
    // `automation_version`, `placement_id` and `step_id` say which step this was: the step `step_id` of
    // the placement `placement_id`, as version `automation_version` of the automation holds it
    // (`AMB-D-1219`). Plain ids with no constraint behind them: the record still
    // says what ran once the placement is taken off. A step of an earlier round may name an earlier
    // version than the run does now. NULL only where the copy it was opened from named none (v154).
    //
    // `exit_id` is the way out it left by, NULL while it is running. It keys the way out as the step
    // that version holds does, and its name is read from there: the live row may since have been
    // renamed or deleted, and the version says what was declared then.
    //
    // `report_withheld` is set where the step was built to carry its report onto the task and the
    // task was closed by then, so the report stayed here alone (`AMB-D-963`).
    //
    // `output_tail` is the last of what a script step wrote to its standard output and its standard
    // error, in the order it was written and without its escape sequences, kept so a failed run can be
    // read (`AMB-D-1016`). An agent's step that failed its run keeps its terminal's screen as it stood
    // there instead (`ops::automation_stop::keep_failed_screen`). Every other step leaves it at ''.
    //
    // `exit_code` is what the program in that agent's step exited with, kept beside its screen where
    // the program ended by itself and the code was heard. NULL on every other step.
    //
    // `placed` is what a clean-room step was handed in its room (`AMB-D-1226`): a JSON list, one entry
    // per file put down there, each the name the step declared it under, the path inside the room it
    // was put down at (`AMB-D-1240`), and where it came from — the input's port, or the file to read's
    // path and the attachment that keeps what it held. An entry an older build wrote may also say it
    // was put down empty for want of one; none is now (`AMB-D-1246`).
    // '' on every other step, and on one whose files were not put down.
    //
    // `room` is where a clean-room step's room is (`AMB-D-1226`): the folder chosen for it as it was
    // opened, outside every git repository, and removed once the step is closed. '' on every other step.
    automation_run_step {
        run_id: fk("automation_run", "RESTRICT"),
        run_task_id: fk_opt("automation_run_task", "RESTRICT"),
        seq: col(COUNT),
        exit_id: col(KEY_REF_OPT),
        report: col(REQ),
        report_withheld: bool_col,
        output_tail: col(REQ),
        status: enum_col("running", "done", "failed", "stopped"),
        started_at: ts_opt,
        ended_at: ts_opt,
        exit_code: col(INT_OPT),
        automation_version: col(INT_OPT),
        placement_id: col(KEY_REF_OPT),
        step_id: col(KEY_REF_OPT),
        placed: col(REQ),
        room: col(REQ),
    }

    // **One value that went in or came out of a step execution**, under the port it went through —
    // `port_id` keys the port as the step the execution ran holds it, in the version it names
    // (`automation_run_step.automation_version`), and its name is read from there: the live row may
    // since have been renamed or deleted, and the version says what was declared then. `exit_id` is the
    // way out it left by, keyed the same way.
    // Which of the three payload columns means anything is `kind`'s to say, the way `attachment`'s
    // mode decides between its two.
    //
    // `from_run_step_id` is where an `in` value came from. `run_step_id` is the step that received
    // it, so without this column the chain from a value back to what produced it is not in the store;
    // an `out` row has nothing to say here and leaves it NULL.
    automation_run_value {
        run_step_id: fk("automation_run_step", "RESTRICT"),
        direction: enum_col("in", "out"),
        exit_id: col(KEY_REF_OPT),
        port_id: col(KEY_REF),
        kind: enum_col("value", "file", "task_take", "task_make"),
        value: col(OPT),
        attachment_id: fk_opt("attachment", "SET NULL"),
        task_id: fk_opt("task", "SET NULL"),
        from_run_step_id: fk_opt("automation_run_step", "RESTRICT"),
    }
}

/// Look up a dataset by name. A dataset's key and its table are the same word (`AMB-D-807`), so this
/// also answers "is this table a record's?".
pub fn dataset(name: &str) -> Option<&'static Dataset> {
    DATASETS.iter().find(|d| d.name == name)
}

/// The plain tables the change feed carries **besides** the records ([`DATASETS`]).
///
/// All three are written by the CLI and drawn on the screen, so a screen that cannot hear them change has
/// only one move left: re-read everything, every time, because it cannot tell what happened
/// (`AMB-D-856`). Naming them here rather than making them datasets is the whole point — [`DATASETS`] is
/// shared by the change feed, the sync snapshot and the export, and these are device-local: what
/// `binding_project_dir` holds is this machine's file paths, and the other two are answers this machine
/// gave, not any project's work. They belong on the feed and on no road out
/// ([`crate::export::WITHHELD_ON_THE_WAY_OUT`], which names them too).
pub const FEED_PLAIN_TABLES: &[&str] = &["binding_project_dir", "hook_optout", "harness_consent"];

/// **The change feed's whitelist**: the name the feed knows `table` by, or `None` for a table it does not
/// collect. This is what the `update_hook` filters on — SQLite reports every row the connection touches,
/// which includes `sqlite_sequence`, `store_meta` and the feed table itself. None of those are rows a
/// reader can re-read by id, and the feed table would feed on its own writes.
///
/// It is a list of its own rather than [`DATASETS`] because those two questions are different ones: what
/// a record *is* decides what travels off this device, and what the feed carries decides what a reader
/// here can be told changed. A plain table passes only by being named in [`FEED_PLAIN_TABLES`], so a
/// table added to the schema tomorrow is still silent until somebody says otherwise.
pub fn feed_table(table: &str) -> Option<&'static str> {
    if let Some(d) = dataset(table) {
        return Some(d.name);
    }
    // Answered off `PLAIN_TABLES` rather than off the name handed in: the feed's `dataset` column is a
    // `&'static str`, and taking it from the declaration is also what keeps a typo in the list above
    // from quietly naming a table that does not exist.
    PLAIN_TABLES.iter().find(|t| FEED_PLAIN_TABLES.contains(&t.name) && t.name == table).map(|t| t.name)
}

plain_tables! {
    /// Store-level singleton scalars that have no per-record dataset, kept as a plain key/value table:
    /// `schema_version` and the format version. These are the store's versioning metadata, not record
    /// fields, so they live here rather than as read-model rows. `value` is nullable so an unset scalar
    /// round-trips.
    store_meta {
        key: text("PRIMARY KEY"),
        value: text_opt,
    }

    /// The change feed: one row per record row a committed transaction touched. It carries the
    /// *instruction* — which dataset, which id, which kind of change — and nothing else: no column
    /// names, no old value, no new value, so a reader that learns a task changed re-reads it from the
    /// truth source and notes bodies stay out of the feed. It records which rows moved, for a machine —
    /// the GUI reads it with a cursor to invalidate exactly the queries that went stale, instead of
    /// re-fetching everything — and it is written by `WriteTx::commit` **inside the operation's own
    /// transaction**, so a committed change always has its feed row (a reader that missed one would
    /// leave a screen wrong, which an after-the-fact append cannot rule out). `id` is the reader's
    /// cursor: monotonic, gap-free enough to say "everything after N" (AUTOINCREMENT, so a truncation
    /// can never hand a later row an id a reader has already passed).
    ///
    /// `project` is **the window the change belongs to** — the one thing here beyond the instruction, and
    /// it is not part of it: it says who may be told, not what happened. A reader closed to one project
    /// (a carrier reading the feed from a cursor, `AMB-D-582`) must be handed that project's changes and
    /// no others, and the row cannot be asked afterwards — a deleted row has no project left to look up,
    /// and a re-homed one names only where it landed. So it is **stamped**, off the very declaration that
    /// moves `project_version` (`WriteTx::touches_project`), for the reason `AMB-D-405` stamps the
    /// outbox's: it is a fact about the moment. No foreign key — a feed row about a deleted project must
    /// stand, that deletion being exactly what its carrier has to hear.
    ///
    /// A change inside two projects at once — a task re-homed — is **one row per window**, because that
    /// is what each window saw: the project it left saw it go, the one it joined saw it arrive. An open
    /// reach reads both and re-reads the row twice, which is one instruction said twice. `NULL` is "no
    /// window": store-wide bookkeeping that moves no project's version, and rows from before this column
    /// existed — both outside every closed reach.
    change_feed {
        id: integer("PRIMARY KEY AUTOINCREMENT"),
        dataset: text,
        row_id: bigint,
        op: text,
        project: bigint_opt,
    }

    /// One project's **sync version**: the `change_feed` id of the last committed transaction that
    /// touched it. This is what a reader outside the store asks when all it needs is *whether* anything
    /// in its window changed (`AMB-D-582`) — one number, monotonic, and left alone by writes in other
    /// projects, so the answer decides a full re-send without anyone reading the feed itself.
    ///
    /// **Stamped, not derived.** The feed says which rows moved but not which project they were in, and a
    /// row that has just been deleted can no longer be asked. So the number is written where the question
    /// is still answerable: the write door declares the entities it touches *before* it touches them
    /// (`store::write_reach::WriteTarget`), which is also what makes a re-homing stamp both ends. Derived
    /// after the fact, a delete would be unattributable and a task leaving a project would never bump the
    /// project it left.
    ///
    /// **The feed's own id, not a counter of its own.** `AUTOINCREMENT` hands no id out twice, so this
    /// never rewinds — not on a truncation of the feed, which only ever removes rows below it — and a
    /// project's version is never above the store's. A project with no row here has not been written
    /// since the table arrived, and reads as `0`, which is below every id the feed will hand out next.
    ///
    /// CASCADE: the number is *about* the project, so it has nothing left to say once the project is gone.
    project_version {
        project_id: integer("PRIMARY KEY REFERENCES project(id) ON DELETE CASCADE"),
        version: bigint,
    }

    /// The **observation outbox**: one row per semantic lifecycle event a committed operation fired
    /// (`task.created`, `task.status_changed`, `comment.added`, …). It is a *sibling* of `change_feed`,
    /// not a layer on it (`AMB-D-367`): the feed carries DB-row *instructions* for the GUI's cache and
    /// cannot say which of the six an `update` split into, nor who drove it — the outbox carries the
    /// **semantic event** instead, with the two things the feed structurally lacks (`actor`, and the
    /// `new_state` an `update` disambiguates). The ops write point *composes* the event from what it alone
    /// knows (the operation kind, the actor, the new state) and `WriteTx` just appends the row it is handed
    /// — the store interprets none of these strings. Written **inside the operation's own transaction**
    /// (`WriteTx::emit_event`), so a committed change always has its event row; unlike the feed, it is
    /// *not* drained from `update_hook`, so the two write paths stay separate. `id` is the reader's cursor
    /// — monotonic and gap-free (AUTOINCREMENT), the same "everything after N" contract the feed offers.
    /// Retention is a separate policy from the feed's window-trim: an event must survive until the drive
    /// has walked it ([`crate::outbox_drive`], `AMB-D-901`), so nothing here is trimmed on the "consumed or
    /// not" basis the feed uses.
    ///
    /// `project` is the one thing here the event did not carry on its own: the project the record was in
    /// **at the moment the event was appended** (`AMB-D-405`), which is what a project's reporting is
    /// routed on. It is stamped rather than looked up later because the
    /// record is not always still there to ask — a deletion's row is gone by the time anyone delivers —
    /// and because a task that moves between the append and the delivery would otherwise route the older
    /// event to its new home. `NULL` means "in no project, or from before this column existed". No foreign
    /// key: an event outlives the record it is about, and a project delete must leave its tasks'
    /// `task.deleted` events standing rather than cascade them away.
    ///
    /// `record` is the other thing the event cannot be asked for later: the **vanished record's own
    /// shape**, as JSON, on the events whose record is gone by the time anyone reads them (`AMB-D-407`).
    /// A live record is read back by name, so only what cannot be read is carried, and it is written at
    /// the append for the same reason `project` is: this is the last
    /// instant the row exists. The store does not interpret it, here or anywhere: what a subscriber needs
    /// out of a deleted record is the subscriber's to decide. `NULL` on every other event, and on a
    /// deletion from before this column existed.
    ///
    /// `parent` is the id of the record the vanished one **hung on** — the task a removed comment belonged
    /// to (`AMB-D-407`). `record_id` names the row the event is about and nothing more, so a subscriber
    /// that hears only "comment 5 is gone" cannot say where it was; this is the one relation a deletion
    /// cannot be asked for afterwards. `NULL` on an event whose record has no parent, and on one from
    /// before the column.
    outbox {
        id: integer("PRIMARY KEY AUTOINCREMENT"),
        event: text,
        record_id: bigint,
        actor: text,
        at: text,
        new_state: text_opt,
        project: bigint_opt,
        record: text_opt,
        parent: bigint_opt,
    }

    /// The **word index's normalised copy** — one row per indexed text face (`AMB-D-450`). It is
    /// derived, never authoritative: [`crate::store_engine::search::rebuild`] reconstructs every row of
    /// it from the record columns it copies, which is why it is a plain table rather than a
    /// [`Dataset`](crate::store_engine::schema::Dataset) — `export` carries the records, and a copy
    /// travelling beside them could only ever come to disagree with them.
    ///
    /// `owner_kind` / `owner_id` name the record polymorphically (as `attachment.target_*` does), so no
    /// `REFERENCES` can hold it and the engine's delete funnel sweeps it by hand. `field` is the column
    /// the copy is of; the three together are the row's key (`search_doc_face`). `norm` is the copy —
    /// the FTS5 index over it (`search_fts`) and the short-term scan both read this one column, so the
    /// two paths can never fold a word differently.
    search_doc {
        id: integer("PRIMARY KEY"),
        owner_kind: text,
        owner_id: bigint,
        field: text,
        norm: text,
    }

    /// The device-local **folder bindings** ([`crate::binding::Registry`]) — every dir pointing at a
    /// project, as a set of `(project, dir)` pairs. The folders bound to one project stand alongside
    /// each other with no order between them (`AMB-D-531`), so the set is the whole shape.
    ///
    /// `id` is what a row can be **pointed at** by (`AMB-D-648`): a task says which bound folder it is
    /// worked in, and it says so by id rather than by path — so moving or renaming the folder leaves the
    /// pointer standing, and re-pointing it (`bind --rebind`) is a write to this row rather than a new
    /// one. The pair stays the row's identity all the same, as `UNIQUE (project_id, dir)`: one folder is
    /// recorded for one project once, which is what the set means. An id and not a pair because a pair a
    /// task carried would be a path string, and a path is exactly what stops being true.
    ///
    /// `AUTOINCREMENT`, for the reason a record's `RECORD_ID` carries it: a folder unbound here is a
    /// row deleted, and without the high-water mark SQLite would hand its number to the next folder
    /// bound — so a task still naming the old row would come to name a folder nobody pointed it at. The
    /// number is retired instead, and a task whose folder is gone reads as having none.
    ///
    /// No `REFERENCES project(id)`: a folder pointer outlives the project it names, which is what makes
    /// the stale-binding warning and pointer recovery possible.
    binding_project_dir {
        id: integer("PRIMARY KEY AUTOINCREMENT"),
        project_id: bigint,
        dir: text,
    } => "UNIQUE (project_id, dir)"

    /// The device-local **read receipts** — a task's last-seen instant. Device-local, export-excluded
    /// overview state, so a plain `task_id → last_seen` table is the faithful shape and the row is
    /// UPSERTed directly; `task_id` is the task's `INTEGER` key, the same identifier a record carries.
    /// The mailbox's single last-seen instant is a scalar and lives in `store_meta` (keyed
    /// `read_receipt.mailbox_last_seen`), not a row.
    read_receipt {
        task_id: integer("PRIMARY KEY"),
        last_seen: text,
    }

    /// The device-local **inbox archive** — the set of inbox items this device has dismissed (a display
    /// filter, not a record table). This is the inbox's only *persistent* state; the mailbox itself is
    /// a computed view over tasks.
    inbox_archive {
        task_id: integer("PRIMARY KEY"),
    }

    /// The device-local **mailbox notified set** — the inbox items this device has already raised an OS
    /// notification for. Device-local: the same item may notify once on each separate install. It
    /// generalises the mailbox's old in-memory "seen this run" baseline into persistent state, so an
    /// arrival is announced exactly once even across restarts — a startup catch-up announces what landed
    /// while the app was closed, and never re-announces it on the next launch. Presence is the whole
    /// content (a set, like `inbox_archive`); the row is keyed by the task's `INTEGER` id.
    mailbox_notified {
        task_id: integer("PRIMARY KEY"),
    }

    /// The **lint-hook opt-out** — the projects Amenbo must not wire the lint into on its own. A row is
    /// written by `hooks uninstall`: an explicit act on one repository, which the device-wide answer
    /// (`config.hook_consent`) would otherwise undo at the next startup by installing again.
    ///
    /// It is a set, not an answer: presence is the whole content, and there is no column for a `yes`
    /// because a `yes` is the absence of a veto plus the device's own answer ([`crate::hooks`]). It is
    /// never read as a mirror of what the hook directory actually holds.
    ///
    /// Keyed by the project's `INTEGER` id, and unlike `binding_project_dir` it declares the reference: the
    /// veto is *about* the project, so it has nothing left to say once the project is gone, and the
    /// cascade retires the row without a GC pass.
    hook_optout {
        project_id: integer("PRIMARY KEY REFERENCES project(id) ON DELETE CASCADE"),
    }

    /// The **AI-harness consent** — whether Amenbo may offer to have this project's folder start its AI
    /// on `amenbo agent` (`AMB-D-440`). One row per project, and the row is the answer: a project with no
    /// row has never been asked, which is what keeps "asked and refused" apart from "never asked".
    ///
    /// Per project, unlike the lint's device-wide answer, because this one's answer changes with the
    /// place: handing a folder's task management to an AI somewhere and keeping it by hand elsewhere is
    /// an ordinary way to work, and the wiring lands in settings a team may share. Per project and not
    /// per provider, too — the question is about the feature, and a second harness appearing later is not
    /// a second question ([`crate::harness`]).
    ///
    /// Device-local like `hook_optout` and for the same reason: it is an answer, not a record of the
    /// project's work, so it is out of `export`'s way and carries no observation event. What it never is
    /// is a mirror of the settings on disk — those are read every time ([`crate::harness::probe`]) and
    /// the two meet only in [`crate::harness::reconcile`].
    ///
    /// CASCADE: the answer is *about* the project, so it has nothing left to say once the project is gone.
    harness_consent {
        project_id: integer("PRIMARY KEY REFERENCES project(id) ON DELETE CASCADE"),
        allowed: integer,
        asked_again: integer,
    }

    /// The device-local **nudge log** — which nudges have already been put to the person here, and when
    /// (`AMB-D-542`). One row per nudge id: presence is what keeps a once-only nudge from being put a
    /// second time, and `at` is when it went out.
    ///
    /// Device-local for the same reason the mailbox's notified set is: the same nudge may be put once on
    /// each separate install, and the tally it was judged on ([`crate::nudge`]) is this machine's.
    ///
    /// Keyed by the nudge's **declared id** ([`crate::nudge::Nudge::id`]) rather than by a row the store
    /// holds, so no `REFERENCES` can hold it — the id names a line of a table compiled into the binary.
    /// A row whose id no build declares any more is inert (nothing asks for it), which is what lets a
    /// nudge be retired without a sweep.
    nudge_fired {
        nudge_id: text("PRIMARY KEY"),
        at: text,
    }

    /// **Where the Viewer's carrier was left** (`AMB-D-884`, `AMB-D-583`) — one row, this device's.
    ///
    /// The carrier reads the backlog out and sends it to a server in the reader's own Cloudflare account,
    /// and what it was left holding is here rather than in a file beside a binary: the carrier is the
    /// body's own now, and the body already has somewhere that travels with a backup and stays out of
    /// every road that leaves.
    ///
    /// **It is not a setting.** Settings are what a person fills in; this is bookkeeping nobody types, and
    /// a screen that showed it would be showing a number they cannot answer and must not edit.
    ///
    /// **Losing it is not damage.** A carrier that comes back with no memory places the whole backlog,
    /// which is exactly what a first run does — one large send and nothing else. What `viewer_pending`
    /// holds is the exception, and that is why it is a table rather than something worked out again.
    ///
    /// The columns are three numbers that mean nothing apart, and nothing apart from the carrier's line in
    /// [`feed_reader`] either. That line's `cursor` is how far the backlog has been **read out**, which is
    /// not how far the server has been **told**: holding them together is what makes a server that will
    /// not take anything drag the reading back with it, and the feed's window turns — what is not copied
    /// out in time is not copied out at all. `placed` is the number the server was last left standing at,
    /// `seq` the ordering it answered with, and `version` the backlog version last sent.
    ///
    /// The last three are about **the server's leftover automation rows** — `automation_launch*` and
    /// `automation_run*` keys an older build placed there, and nothing reads any more. `strays` is whether
    /// any are there: `NULL` is "not read yet", `0` "none", `1` "some". It is read once per server, which
    /// is why it lives here: pointing the store at a server it has not sent to throws this row away, and
    /// the next server is read anew. v153 sent every device back to "not read yet" once, when
    /// `automation_launch*` joined the keys looked for.
    /// `strays_read_to` is the `seq` a reading that stopped part way got to, in decimal (`NULL` is "from
    /// the beginning"), and `strays_gone_at` is the moment the last of those rows was deleted from the server
    /// (`NULL` is "not yet"), so deleting a few a day can go on across days and stop once it is done.
    ///
    /// The last two are about **the `reread` that ends the deleting**. On a build 4 Worker it rewrites
    /// every row the server holds, about two rows written per key, so it is sent only where that fits what
    /// is left of the day. `keys_kept` is how many keys the deleting has read past that stay on the server
    /// (`NULL` is none yet), counted across turns, and `reread_waits` is `1` where the deleting got to the
    /// end and that `reread` did not fit — which is when the user is asked to set the Viewer up again.
    viewer_send {
        id: integer("PRIMARY KEY CHECK (id = 1)"),
        version: bigint,
        placed: bigint,
        seq: bigint,
        quiet_until: text_opt,
        spent: bigint,
        spent_on: text_opt,
        build: bigint,
        last_placed_at: text_opt,
        strays: bigint_opt("CHECK(strays IN (0, 1))"),
        strays_read_to: text_opt,
        strays_gone_at: text_opt,
        keys_kept: bigint_opt,
        reread_waits: bigint_opt("CHECK(reread_waits IN (0, 1))"),
    }

    /// **What has been read out of the backlog for the Viewer and has not landed yet**, oldest first
    /// (`AMB-D-884`).
    ///
    /// It holds the rows themselves rather than the keys to read them back by, so a send needs nothing
    /// else — no second reading of a backlog that has moved on, and no guessing that a row which cannot be
    /// read back must have been deleted. What it costs is the room.
    ///
    /// **The queue is the mark.** A send takes from the front and drops what landed, so there is no
    /// separate record of how far it got — one that could disagree with the queue is one that can lose a
    /// record. The carrier's cursor in [`feed_reader`] already says the backlog was read that far, which
    /// is why dropping these rows and keeping that number loses whatever had been copied out and not yet
    /// sent.
    ///
    /// `body` is the row as it was copied out, in the clear: sealing happens on the way out, so what waits
    /// here is what the backlog held. A deletion carries none — the key and the word are the whole of it.
    viewer_pending {
        id: integer("PRIMARY KEY AUTOINCREMENT"),
        record_key: text,
        op: text("CHECK(op IN ('put', 'del'))"),
        body: text_opt,
    }

    /// **What the repair last counted, and when it said so** (`AMB-D-884`, `AMB-D-814`) — one row, this
    /// device's.
    ///
    /// Comparing the server with this machine is cheap and placing the difference is not: a backlog that
    /// has drifted whole is tens of thousands of writes, which is a large part of a free Cloudflare plan's
    /// day. So the first press counts and says the number, and the second places it — and this row is what
    /// stands between them, since the two presses are two runs of a process that remembers nothing.
    ///
    /// **It is not the carrier's memory**, and it is kept apart from [`viewer_send`] for that reason: a
    /// turn reads that row, sends, and writes it back, so a count landing in the middle of one would be
    /// written over by the turn that never saw it.
    ///
    /// `asked_at` is when the number was shown. Past the window a press counts again rather than placing:
    /// what a person consented to is the number they were shown, and a store that has moved since is one
    /// they were shown nothing about.
    viewer_asked {
        id: integer("PRIMARY KEY CHECK (id = 1)"),
        asked_at: text,
        to_place: bigint,
        to_drop: bigint,
    }

    /// **Whether this device carries to the Viewer at all** (`AMB-D-884`) — one row, this device's.
    ///
    /// It is the one thing here a person throws rather than something Amenbo works out, which is why it
    /// is a table of its own and not a column on [`viewer_send`]: standing up a server the store has not
    /// sent to throws that row away, and a switch that came back on because somebody pressed setup is a
    /// switch nobody threw.
    ///
    /// **An absent row is on.** The switch only decides anything once a server exists, and standing one up
    /// is the act of asking for this — so a device that has never touched the switch is one that wants
    /// what it set up. Off means neither the reading nor the placing happens; back on, the feed's window
    /// has very likely turned, and the whole backlog is placed again, which is what a window that turns
    /// costs and not a fault.
    ///
    /// The row is written whole or not at all, and not at all is the answer above — so `sending` needs no
    /// default and is never read without one.
    viewer_switch {
        id: integer("PRIMARY KEY CHECK (id = 1)"),
        sending: integer("CHECK(sending IN (0, 1))"),
    }

    /// **Who reads the change feed through the store, and how far each has read** — one line per reader
    /// that registered (`AMB-D-582`).
    ///
    /// The feed only keeps a window, and the store trims it as it writes. A reader whose place nobody
    /// but itself knows is one the trim cannot wait for, so the window turning under it costs a reading of
    /// the whole store. A reader that keeps its place here is one the trim can see.
    ///
    /// `name` is the reader's own, a word compiled into the binary — today only the Viewer's carrier
    /// (`viewer`). `cursor` is the feed's number it has read up to. `reading` is whether it reads now: `0`
    /// for a reader that is switched off or has not read anything yet, which nothing waits for. **An absent
    /// line is a reader that does not read**, which is also what a reader whose memory was thrown away
    /// stands at.
    ///
    /// Readers that do not register — the desktop app's screen, whoever calls `Store::sync_changes` — keep
    /// their own place, and read the whole store again when the window has turned past it.
    ///
    /// Not on the change feed ([`FEED_PLAIN_TABLES`](crate::store_engine::schema::FEED_PLAIN_TABLES)): a
    /// reader writes its line every time it reads, and the feed would grow by one record for every reading
    /// it carried.
    feed_reader {
        name: text("PRIMARY KEY"),
        cursor: bigint,
        reading: integer("CHECK(reading IN (0, 1))"),
    }
}

/// The one line of [`schema_sql`] that is not DDL, named so that [`genesis_sql`] can lift it out.
pub const JOURNAL_MODE_SQL: &str = "PRAGMA journal_mode = WAL;";

/// [`schema_sql`], split into the part that must be issued on its own and the part that may be wrapped
/// in a transaction — which is how a store is actually born ([`super::super::store_engine`]'s `init`).
///
/// **The text stays whole; only its execution is split.** `schema_sql`'s output is frozen verbatim, one
/// file per version (`schema_frozen`, which is test-only), and those files are append-only — so a
/// store's shape cannot be made to depend on how the shape is run. Everything a version's frozen file
/// records is still exactly what `schema_sql` emits.
///
/// The split is worth making for two reasons that pull the same way. A `PRAGMA` inside a transaction is
/// not refused, it is **quietly ignored**, so a wrapped batch that carried this one would leave the store
/// in the rollback journal and nothing would say so. And the journal mode decides what the DDL after it
/// costs: in the rollback journal every statement writes, syncs and unlinks a journal file, where the WAL
/// takes an append — so the sixty-odd `CREATE`s are far cheaper on the far side of the switch.
pub fn genesis_sql() -> (&'static str, String) {
    genesis_sql_from(&schema_sql())
}

/// [`genesis_sql`], for DDL that is not this build's — a frozen shape a test builds an older store from
/// (`schema_frozen`). The split is the same one, made in one place, so a store raised from a frozen file
/// is raised the way a store is raised.
pub fn genesis_sql_from(ddl: &str) -> (&'static str, String) {
    (JOURNAL_MODE_SQL, ddl.replace(JOURNAL_MODE_SQL, ""))
}

/// [`genesis_sql`] for a store that is already there: the same split over the DDL that leaves out
/// [`STEP_COLUMN_INDEX_SQL`], which names columns an older store has yet to gain. On such a store
/// creating what is missing is all the batch does, and those indexes are the chain's to make.
pub fn open_sql() -> (&'static str, String) {
    genesis_sql_from(&open_ddl())
}

/// Extra DDL not derived from any declaration: the journal mode and the read-model indexes the query
/// layer needs.
///
/// **Every index here must be creatable on the oldest store this build still opens** ([`super::migrate`]'s
/// baseline), because this batch runs at open, *before* the version chain has carried that store forward
/// — an index over a column a chain step adds would fail on exactly the store that step exists for. So an
/// index over a column a step adds belongs **in that step**, next to the `ALTER TABLE` that adds it, the
/// same division the tables already follow: this DDL is genesis, and the chain owns evolution
/// (`AMB-D-231`). A test holds the rule (`the_genesis_ddl_applies_to_a_baseline_store`). An index that
/// came later than the step that added its column is in [`STEP_COLUMN_INDEX_SQL`].
const EXTRA_SQL: &str = r#"
PRAGMA journal_mode = WAL;

-- Foreign-key indexes for the read layer's correlated subqueries over child tables
-- (`read::list_task_ids`: the project placement EXISTS + the `order` sort's per-row placement
-- lookup and the ready/blocked dependency EXISTS). Without them every such subquery table-scans the
-- whole child table once per task — O(tasks × child), i.e. O(N²) on an unfiltered board page, which
-- is seconds rather than milliseconds on a board of ten thousand tasks.
CREATE INDEX IF NOT EXISTS task_dependency_by_task   ON task_dependency(task_id);
CREATE INDEX IF NOT EXISTS task_dependency_by_blocker ON task_dependency(blocked_by_id);
-- A word filter spans comment bodies: `read::task_text_term` reaches a task's comments through this
-- index on its way to their copies in `search_doc`. Without it that subquery scans every comment once
-- per task; keyed by `task_id` it seeks only the task's own comments (O(result)).
CREATE INDEX IF NOT EXISTS task_comment_by_task       ON task_comment(task_id);
-- A decision's `comment list` seeks its own comments by `decision_id` (mirrors `task_comment_by_task`),
-- so the read stays O(result) instead of scanning every decision comment.
CREATE INDEX IF NOT EXISTS decision_comment_by_decision ON decision_comment(decision_id);
-- The decision→decision edges, read in both directions. Forward (what this decision supersedes/amends)
-- seeks by `decision_id`; reverse (who superseded/amended it — a derived view, never a stored flag)
-- seeks by `target_decision_id`.
-- The forward index is UNIQUE over the pair, so one decision cannot hold two edges to the same target:
-- `supersedes` (the target is historicised) and `amends` (the target stays current) contradict. Dropping
-- an edge deletes the row, so it leaves the index and the pair can be drawn again.
CREATE UNIQUE INDEX IF NOT EXISTS decision_edge_pair ON decision_edge(decision_id, target_decision_id);
CREATE INDEX IF NOT EXISTS decision_edge_by_target ON decision_edge(target_decision_id);
-- A task's decisions, sought by `task_id`. The search for the tasks a free seat may take asks of every
-- task whether a decision linked to it is still open, and a task's decisions are read with the task;
-- unindexed each ask scans every link ever drawn (`AMB-D-1282`). There from the table's first shape.
CREATE INDEX IF NOT EXISTS decision_task_link_by_task ON decision_task_link(task_id);
-- FK index over the task↔value link of the dimension model, so an axis filter's EXISTS seeks a task's
-- own assignments instead of scanning the whole link table (the convention every child table follows:
-- task_dependency_by_task etc.). No read path consumes it yet; it is here so that moving the axes onto
-- the link table cannot reintroduce the O(N²) scan the other FK indexes exist to prevent.
CREATE INDEX IF NOT EXISTS task_dimension_value_by_task ON task_dimension_value(task_id);
-- The decision side's FK index, and there for the same reason: a decision's own assignments are sought
-- rather than found by scanning the whole link table — the sweep its delete op reads, and the axis
-- filter the read layer grows onto it.
CREATE INDEX IF NOT EXISTS decision_dimension_value_by_decision ON decision_dimension_value(decision_id);
-- A task's commit SHAs. The pair is UNIQUE so the same commit cannot be recorded twice on one task
-- (the ops layer reads this to stay idempotent, and the door normalises case so two spellings of one
-- SHA cannot slip past it). The `by_sha` index is the reverse chain (SHA → tasks) the later filter
-- seeks by; without it that lookup scans every row. `by_task` is the FK index every child table keeps,
-- so a task's own commits (and the ready/detail subqueries) seek instead of scanning the whole table.
CREATE UNIQUE INDEX IF NOT EXISTS task_commit_task_sha ON task_commit(task_id, sha);
CREATE INDEX IF NOT EXISTS task_commit_by_sha  ON task_commit(sha);
CREATE INDEX IF NOT EXISTS task_commit_by_task ON task_commit(task_id);
-- The session a task or a decision was made in (`AMB-D-897`). One row an owner, so the owner's key is
-- the natural one and the index is UNIQUE — a second row would be a second answer to a question with
-- one. It doubles as the FK index every child table keeps: the detail screen seeks its owner's row
-- rather than scanning the table.
CREATE UNIQUE INDEX IF NOT EXISTS task_made_in_by_task ON task_made_in(task_id);
CREATE UNIQUE INDEX IF NOT EXISTS decision_made_in_by_decision ON decision_made_in(decision_id);
-- One secret per (layer, area, owner, field): the address is the natural key, so the write boundary
-- upserts a credential by finding this row rather than appending a second. `owner_id` is nullable — the
-- Viewer's keys hang off no row — and SQLite counts NULLs in an index as distinct, which would let a
-- second copy of the same device-wide secret in beside the first; `COALESCE(owner_id, 0)` is what closes
-- that, `0` being a value no row's id ever is. The device layer needs a restatement of its own for the same
-- reason: its `project_id` is NULL, so the general index says nothing about it.
CREATE UNIQUE INDEX IF NOT EXISTS secret_address ON secret(project_id, area, COALESCE(owner_id, 0), field_key);
CREATE UNIQUE INDEX IF NOT EXISTS secret_address_device ON secret(area, COALESCE(owner_id, 0), field_key) WHERE project_id IS NULL;
-- Which projects a notification target carries (`AMB-D-885`), sought from the target. The table's own
-- `UNIQUE (project_id, target_id)` already seeks the other way — this project's targets — but leads on
-- the project, so the count a delete asks for ("two projects use this") would scan every row in the
-- table. The delete is where that count is read, and it is read before anything goes.
CREATE INDEX IF NOT EXISTS project_notify_target_by_target ON project_notify_target(target_id);
-- The read layer's own two seeks over the task table: `status` narrows a mailbox query, and
-- `project_id` — placement is folded onto the task — scopes every list to one project.
CREATE INDEX IF NOT EXISTS task_by_status    ON task(status);
CREATE INDEX IF NOT EXISTS task_by_project   ON task(project_id);
-- A project's tasks in the order they are laid out, for the pages that keep tasks tied by dependencies
-- together (`read::grouped_list_page`). Led by the status, it finds the first of the open tasks without
-- reading the closed ones; without it, the last of the closed ones. Read in order off the index, a page
-- stops at the tasks it needs, however many the project has.
CREATE INDEX IF NOT EXISTS task_by_project_status_order ON task(project_id, status, order_key);
CREATE INDEX IF NOT EXISTS task_by_project_order ON task(project_id, order_key);
-- The same with the assignee ahead of the order, for the board's `todo` column, which puts a person's tasks
-- first (`read::board_column_page`): however few they are, they are found without reading the rest.
CREATE INDEX IF NOT EXISTS task_by_project_status_assignee_order ON task(project_id, status, assignee_kind, order_key);
-- The tasks that carry a due day, and only those. Partial, because the question every read of it puts
-- is about dated work — "is anything still owed a warning" (the tick's banner, `AMB-D-718`), and the
-- warning's own windows — so the tasks with no day on them are not a smaller answer, they are no part of
-- the question. On a store where due days are barely used that is an index of a handful of rows instead
-- of one entry per task, and the EXISTS that says "nothing is dated here" is answered off it rather than
-- by reading every task. `due_on` is a genesis column, so this belongs here rather than in a step.
CREATE INDEX IF NOT EXISTS task_by_due ON task(due_on) WHERE due_on IS NOT NULL;
-- The project slug's uniqueness. This index *is* the constraint — the column decl cannot carry
-- `UNIQUE` (see `SLUG`). NULLs are distinct in SQLite, so rows without a slug coexist.
CREATE UNIQUE INDEX IF NOT EXISTS project_by_slug ON project(slug);
-- One copy per text face. The triple is the natural key, so a field write upserts the face it already
-- has rather than appending a second, and its leading columns serve the read that seeks one record's
-- own faces (`owner_kind`, `owner_id`) — which is how a word filter stays O(result) instead of walking
-- the whole index once per candidate row.
CREATE UNIQUE INDEX IF NOT EXISTS search_doc_face ON search_doc(owner_kind, owner_id, field);
-- What hangs off a record, seekable from the record. `attachment` is polymorphic, so the pair is what a
-- lookup has (`read::attachment_term`, and the delete op's own sweep); without the index each such
-- lookup scans every attachment in the store once per candidate row.
CREATE INDEX IF NOT EXISTS attachment_by_target ON attachment(target_type, target_id);
-- Which run handled a given task. The run side already seeks its own rows by `run_id`, but the
-- question a task's screen puts is the other way round — "what has been run on this one" — and
-- without this index that lookup scans every row of the table once per task asked about.
CREATE INDEX IF NOT EXISTS automation_run_task_by_task ON automation_run_task(task_id);
-- A run's own steps, sought by `run_id`. Every read of a run — the list of runs under way, a run's
-- card, the step a run is on — asks for these rows, and without the index each ask scans the whole
-- table, which grows by a row for every step every run has taken. `seq` follows `run_id` so a run's
-- steps come back in order off the index rather than through a sort. Both columns are there from the
-- table's first shape, so this belongs here rather than in a step.
CREATE INDEX IF NOT EXISTS automation_run_step_by_run ON automation_run_step(run_id, seq);
-- What an automation's definition and its runs are read through, sought by the row they hang off. The
-- watch reads them again every second and every run's start reads them, once per automation, run and
-- step, so unindexed each read scans its whole table, which grows with every automation defined and
-- every run taken (`AMB-D-1282`). Every column here is there from its table's first shape, so these
-- belong here rather than in a step; the ones over a column a step added are in
-- `STEP_COLUMN_INDEX_SQL`. `direction` follows the owner on a port, because the ports of one side are
-- what a step's ports are asked for.
CREATE INDEX IF NOT EXISTS automation_port_by_owner ON automation_port(owner_kind, owner_id, direction);
CREATE INDEX IF NOT EXISTS automation_exit_by_owner ON automation_exit(owner_kind, owner_id);
CREATE INDEX IF NOT EXISTS automation_cfg_by_owner ON automation_cfg(owner_kind, owner_id);
CREATE INDEX IF NOT EXISTS automation_action_step_by_action ON automation_action_step(action_id);
CREATE INDEX IF NOT EXISTS automation_placement_by_automation ON automation_placement(automation_id);
CREATE INDEX IF NOT EXISTS automation_role_by_automation ON automation_role(automation_id);
CREATE INDEX IF NOT EXISTS automation_trigger_by_automation ON automation_trigger(automation_id);
CREATE INDEX IF NOT EXISTS automation_step_file_by_step ON automation_step_file(step_id);
CREATE INDEX IF NOT EXISTS automation_step_mcp_by_step ON automation_step_mcp(step_id);
CREATE INDEX IF NOT EXISTS automation_launch_by_status ON automation_launch(status);
CREATE INDEX IF NOT EXISTS automation_launch_by_automation ON automation_launch(automation_id);
CREATE INDEX IF NOT EXISTS automation_pending_start_by_role ON automation_pending_start(role_id);
CREATE INDEX IF NOT EXISTS automation_run_by_status ON automation_run(status);
CREATE INDEX IF NOT EXISTS automation_run_by_automation ON automation_run(automation_id);
CREATE INDEX IF NOT EXISTS automation_run_pass_by_run ON automation_run_pass(run_id);
CREATE INDEX IF NOT EXISTS automation_run_task_by_run ON automation_run_task(run_id);
CREATE INDEX IF NOT EXISTS automation_run_value_by_step ON automation_run_value(run_step_id);
-- A stretch of a run's own steps, sought by `run_task_id`: a step opened later in the stretch is handed
-- the story of the steps before it (`read::automation_run_steps_of_task`), so every opening asks for
-- these rows, and unindexed each ask scans every step every run has taken (`AMB-D-1282`). `seq` follows
-- so they come back in order off the index. The column is there from the table's first shape.
CREATE INDEX IF NOT EXISTS automation_run_step_by_run_task ON automation_run_step(run_task_id, seq);
-- Where a value was handed on from, sought by the step execution it came from: letting a round's steps
-- go asks for the values handed on from each of them, and SQLite asks the same for the foreign key as a
-- step's row is written or deleted, so unindexed each scans every value every run has handed over
-- (`AMB-D-1282`). The column is there from the table's first shape.
CREATE INDEX IF NOT EXISTS automation_run_value_by_from_step ON automation_run_value(from_run_step_id);
-- One hold of the triggers for every project and one for each project (`AMB-D-1275`). The project is
-- the natural key, and NULL is the hold of every project, which SQLite would count as distinct from
-- another NULL; `COALESCE(project_id, 0)` closes that, `0` being a value no project's id ever is.
-- A record is written a field at a time, its row first holding its id alone (`StoreEngine::set_field`),
-- so a project's row reads as every project's until its `project_id` lands. `held_at` is written after
-- it and is never empty on a hold, so the index counts only rows that have it.
CREATE UNIQUE INDEX IF NOT EXISTS automation_trigger_hold_scope ON automation_trigger_hold(COALESCE(project_id, 0)) WHERE held_at <> '';
-- The trigram index over that copy, and the three triggers that keep it in step. External-content
-- (`content='search_doc'`), so the text is stored once: the index holds only the trigrams, and the row
-- it points at is the copy itself. The triggers are the seam — a doc row cannot be written without its
-- trigrams following, whatever code wrote it — and they are pure SQL because the folding
-- (`store_engine::search::normalize`) has already happened by the time a row reaches this table.
CREATE VIRTUAL TABLE IF NOT EXISTS search_fts
    USING fts5(norm, content = 'search_doc', content_rowid = 'id', tokenize = 'trigram');
CREATE TRIGGER IF NOT EXISTS search_doc_insert AFTER INSERT ON search_doc BEGIN
    INSERT INTO search_fts(rowid, norm) VALUES (new.id, new.norm);
END;
CREATE TRIGGER IF NOT EXISTS search_doc_delete AFTER DELETE ON search_doc BEGIN
    INSERT INTO search_fts(search_fts, rowid, norm) VALUES ('delete', old.id, old.norm);
END;
CREATE TRIGGER IF NOT EXISTS search_doc_update AFTER UPDATE ON search_doc BEGIN
    INSERT INTO search_fts(search_fts, rowid, norm) VALUES ('delete', old.id, old.norm);
    INSERT INTO search_fts(rowid, norm) VALUES (new.id, new.norm);
END;
"#;

/// The indexes over a column a step added to a table that was already there, which [`EXTRA_SQL`] cannot
/// carry: it runs on every open, before the chain, and on a store older than the column it would fail
/// with `no such column` (see `EXTRA_SQL`). The index came later than the column, so the step that added
/// the column does not make it either. They are made by the step that brought them in (v174, v177) on a
/// store that is already there, and by genesis on a store being born, which no step runs on — and on nothing
/// else, so an open never names a column the store has yet to gain ([`open_sql`]).
///
/// `automation_edge` and `automation_wire` gained their owner at v53, `automation_action` its built-in at
/// v68, and `automation_run` its launch at v120. Read for the same reason as the ones in `EXTRA_SQL`
/// beside them: an automation's picture, the built-in action of a version, and the runs of a launch are
/// read again every second and at every run's start (`AMB-D-1282`).
///
/// `task` gained its role at v103 and the step it was made in at v124, and `task_comment` the step it was
/// written in at v50. The first index keeps the search for the tasks a role may take off the project's
/// closed tasks. The other two are for the foreign keys: SQLite looks for the rows naming a step as the
/// step's row is written or deleted, and unindexed it reads every task and every comment to do so.
const STEP_COLUMN_INDEX_SQL: &str = r#"
CREATE INDEX IF NOT EXISTS automation_edge_by_owner ON automation_edge(owner_kind, owner_id);
CREATE INDEX IF NOT EXISTS automation_wire_by_owner ON automation_wire(owner_kind, owner_id);
CREATE INDEX IF NOT EXISTS automation_action_by_builtin ON automation_action(builtin, builtin_version);
CREATE INDEX IF NOT EXISTS automation_run_by_launch ON automation_run(launch_id);
CREATE INDEX IF NOT EXISTS task_by_project_status_role ON task(project_id, status, role_id);
CREATE INDEX IF NOT EXISTS task_by_made_in_run_step ON task(made_in_run_step_id);
CREATE INDEX IF NOT EXISTS task_comment_by_run_step ON task_comment(automation_run_step_id);
"#;

/// The `CREATE TABLE IF NOT EXISTS` DDL for the plain tables: exactly the columns declared, in the order
/// declared, plus the table-level constraint if it has one. Nothing implicit — no `id`, no audit columns
/// (a plain table is not a record).
fn plain_tables_ddl(tables: &[PlainTable]) -> String {
    let mut sql = String::new();
    for t in tables {
        let width = t.columns.iter().map(|c| c.name.len()).max().unwrap_or(0);
        sql.push_str(&format!("CREATE TABLE IF NOT EXISTS {} (\n", t.name));
        let mut lines: Vec<String> =
            t.columns.iter().map(|c| format!("    {:<width$} {}", c.name, c.decl)).collect();
        lines.extend(t.constraint.map(|c| format!("    {c}")));
        sql.push_str(&lines.join(",\n"));
        sql.push_str("\n);\n");
    }
    sql
}

/// The per-dataset `CREATE TABLE IF NOT EXISTS` DDL for the registry: `id` primary key plus each
/// type-specific column and the universal [`AUDIT`] columns.
fn tables_ddl(datasets: &[Dataset]) -> String {
    let mut sql = String::new();
    for d in datasets {
        sql.push_str(&format!("CREATE TABLE IF NOT EXISTS {} (\n    id {RECORD_ID}", d.name));
        for c in d.columns.iter().chain(AUDIT) {
            sql.push_str(&format!(",\n    {} {}", c.name, c.decl));
        }
        if let Some(c) = d.constraint {
            sql.push_str(&format!(",\n    {c}"));
        }
        sql.push_str("\n);\n");
    }
    sql
}

/// The `id` declaration for a **record** table: an `INTEGER PRIMARY KEY` — SQLite's rowid alias, so the
/// key is the B-tree itself and `task.id`/`decision.id` carry the conversational number.
/// `AUTOINCREMENT` is what makes that number a **name** now that deletes are physical: without it SQLite
/// reuses the largest deleted rowid, so deleting the newest task would hand its number to the next one,
/// and every reference to that number made outside the store would resolve to a different task. With it
/// the high-water mark is kept in `sqlite_sequence` and a delete never lowers it, so a number, once
/// issued, is retired ([`super::read::next_id`] reads that mark, not `MAX(id)`). The redundant-looking
/// `NOT NULL` is for whoever reads the schema back: a rowid alias never holds NULL, but SQLite does not
/// say so in `pragma_table_info` — the key reads as nullable there unless the declaration spells it out,
/// which would let the key be taken for an `Option` the store can never produce.
const RECORD_ID: &str = "INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL";

/// Build the base DDL for the truth-source: every read-model table (from the registry) plus the
/// engine and its indexes, and the [`PLAIN_TABLES`] beside them — the folder bindings and the
/// device-local task-keyed sets, none of which carries the record shape ([`crate::overview`] is the
/// read/write path onto those). The read model's secondary indexes ride along in `EXTRA_SQL`, under the
/// rule stated there, and those over a column a step added in [`STEP_COLUMN_INDEX_SQL`]. Every record
/// table is born [`RECORD_ID`]-keyed; a store whose rows are still ULID-keyed ([`is_legacy_keyed`]) is
/// one `store::open` refuses rather than writing integer-keyed tables beside its ULID-keyed ones.
///
/// **What this owes.** Every version's output is frozen verbatim under
/// `store_engine::schema_frozen` (`AMB-D-375`), so moving anything here comes with a step to carry
/// existing stores and a new frozen file; the freeze check goes red until both are there. Append the
/// step, then `make schema-freeze` writes the file.
pub fn schema_sql() -> String {
    let mut sql = open_ddl();
    sql.push_str(STEP_COLUMN_INDEX_SQL);
    sql
}

/// [`schema_sql`] without [`STEP_COLUMN_INDEX_SQL`]: what every open of a store that is already there
/// runs, before the chain has carried it forward.
fn open_ddl() -> String {
    let mut sql = tables_ddl(DATASETS);
    sql.push_str(&plain_tables_ddl(PLAIN_TABLES));
    sql.push_str(EXTRA_SQL);
    sql
}

/// The DDL for one dataset's table under `table` (which need not be the dataset's own name — a
/// rebuild migration creates the replacement beside the original). The column set comes from the
/// registry, so a rebuilt table is exactly what a fresh store would have gotten.
pub fn table_ddl(d: &Dataset, table: &str) -> String {
    let mut sql = format!("CREATE TABLE {table} (\n    id {RECORD_ID}");
    for c in d.all_columns() {
        sql.push_str(&format!(",\n    {} {}", c.name, c.decl));
    }
    if let Some(c) = d.constraint {
        sql.push_str(&format!(",\n    {c}"));
    }
    sql.push_str("\n);\n");
    sql
}

/// Does this store still carry the **ULID `TEXT`** key space of a pre-consolidation store? Every store
/// this build writes keys its record tables on `INTEGER` ([`RECORD_ID`]), and this build has no way to
/// re-key a TEXT-keyed one, so the answer feeds a refusal rather than a branch
/// (`store::open::ensure_integer_keyed`) instead of half-migrating a store it cannot finish. Every
/// record table is asked, not just `task`, because a store can predate any one of them; a store
/// carrying none of them is new, and new means integer-keyed. The question is raw by necessity: what is
/// asked is *what the store's columns actually are* — the physical schema of a file this build has not
/// migrated — so it is asked through SQLite's own catalogue (`sqlite_master`, `pragma_table_info`).
/// Naming the `id` column through `col::` would only say what the registry believes, which is precisely
/// the belief under test.
pub fn is_legacy_keyed(conn: &rusqlite::Connection) -> rusqlite::Result<bool> {
    let tables: Vec<&str> = DATASETS.iter().map(|d| d.name).collect();
    let list = tables.iter().map(|t| format!("'{t}'")).collect::<Vec<_>>().join(",");
    conn.query_row(
        &format!(
            "SELECT EXISTS( \
               SELECT 1 FROM sqlite_master m JOIN pragma_table_info(m.name) c \
                 WHERE m.type = 'table' AND m.name IN ({list}) \
                   AND c.name = 'id' AND upper(c.type) <> 'INTEGER')"
        ),
        [],
        |r| r.get(0),
    )
}

/// Is `table` part of the **word index** rather than the store's content — the normalised copy, the FTS5
/// virtual table over it, or one of the shadow tables FTS5 keeps beside itself
/// (`search_fts_data`, `search_fts_idx`, `search_fts_docsize`, `search_fts_config`)?
///
/// The distinction is what an emptiness question needs: the index is derived from records
/// ([`crate::store_engine::search`]), so a row here is never a record someone would lose, and FTS5's own
/// bookkeeping holds rows from the moment the table is created — a fresh store would otherwise read as
/// content-bearing the instant genesis ran.
pub fn is_derived_index_table(table: &str) -> bool {
    table == crate::store_engine::search::DOC_TABLE
        || table.starts_with(crate::store_engine::search::FTS_TABLE)
}

/// Does this store hold **no record in any table** — the emptiness proof the writing open takes before
/// it may clear a pre-consolidation store to genesis (`store::open::reconcile_legacy_key_space`).
/// Every table SQLite carries is asked, **bar** its own `sqlite_%` bookkeeping, this
/// build's `store_meta` (store-level scalars — the schema/format stamps, never records) and the word
/// index ([`is_derived_index_table`], which holds a copy of records rather than records, and whose FTS5
/// bookkeeping carries rows from the moment the index is created); one row anywhere else makes the store
/// non-empty. The tables are enumerated from `sqlite_master`, not the
/// registry, on purpose: a pre-consolidation store carries tables the registry no longer declares
/// (`story`, `oplog`), and a row in one of those must count too — clearing a store that still holds one
/// would destroy it. Raw by necessity for the same reason [`is_legacy_keyed`] is: the question is asked
/// of a file this build has not migrated, so it is asked through SQLite's own catalogue.
pub fn table_content_is_empty(conn: &rusqlite::Connection) -> rusqlite::Result<bool> {
    let mut stmt = conn.prepare(
        "SELECT name FROM sqlite_master \
           WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name <> 'store_meta'",
    )?;
    let tables = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .filter(|t| !is_derived_index_table(t));
    for table in tables {
        // `table` is an identifier read back from `sqlite_master`, not caller input; quote it as an
        // identifier (doubling any embedded quote) since it cannot be bound as a parameter.
        let has_row: bool = conn.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM \"{}\")", table.replace('"', "\"\"")),
            [],
            |r| r.get(0),
        )?;
        if has_row {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every name in [`FEED_PLAIN_TABLES`] is a table that exists, and none of them is a record's. A name
    /// nothing answers to would be silently inert — the feed would go on not collecting the table, and the
    /// screen would go on re-reading everything, with the list saying otherwise. And a record's name here
    /// would be the duplicate the two lists were split to avoid.
    #[test]
    fn every_plain_table_the_feed_carries_is_a_plain_table_that_exists() {
        for name in FEED_PLAIN_TABLES {
            assert!(PLAIN_TABLES.iter().any(|t| &t.name == name), "`{name}` is no plain table");
            assert!(dataset(name).is_none(), "`{name}` is a record's — it is on the feed already");
            assert_eq!(feed_table(name), Some(*name), "and the whitelist answers for it");
        }
        // The other side of the door: a plain table nobody named is not collected.
        assert_eq!(feed_table("nudge_fired"), None, "a plain table nobody named stays silent");
        assert_eq!(feed_table("change_feed"), None, "and the feed does not feed on itself");
    }

    /// The events a project may report are the catalog's own, and the column says so in a second
    /// spelling (`AMB-D-885`). The two are held to each other here rather than by everyone remembering:
    /// a name added to `crate::lifecycle` and not to the `CHECK` would be a subscription the store
    /// refuses, and one dropped from the catalog would be a row nothing can ever fire.
    ///
    /// `store.changed` is the fourteenth and is deliberately absent: it says only that *something*
    /// moved, which is a signal for a mirror to re-read on and nothing a person is told.
    #[test]
    fn the_events_a_project_may_report_are_the_catalog_minus_the_ledgers_signal() {
        let decl = dataset("project_notify_event")
            .expect("the dataset is declared")
            .columns
            .iter()
            .find(|c| c.name == "event")
            .expect("the column is declared")
            .decl;
        for event in crate::lifecycle::V1_EVENTS {
            let named = decl.contains(&format!("'{event}'"));
            if event == crate::lifecycle::name::STORE_CHANGED {
                assert!(!named, "`{event}` is the ledger's signal — no project subscribes to it");
            } else {
                assert!(named, "`{event}` is in the catalog but not in the column's CHECK");
            }
        }
    }

    /// What a store is born from is run in two pieces, and the second is wrapped in a transaction
    /// ([`genesis_sql`]). A statement that cannot live in one has to be in the first piece. `PRAGMA` is
    /// the one that bites: inside a transaction it is not refused, it is **quietly ignored** — a
    /// `journal_mode` left in the wrapped half would leave the store in the rollback journal and nothing
    /// anywhere would go red. So the wrapped half is held to DDL, statement by statement.
    #[test]
    fn nothing_a_transaction_would_swallow_is_left_in_the_wrapped_half() {
        let (apart, wrapped) = genesis_sql();
        assert_eq!(apart, JOURNAL_MODE_SQL, "the journal mode is what is issued on its own");
        for line in wrapped.lines().map(str::trim_start) {
            let head = line.split_whitespace().next().unwrap_or("").to_uppercase();
            assert!(
                !matches!(head.as_str(), "PRAGMA" | "BEGIN" | "COMMIT" | "VACUUM" | "ATTACH" | "DETACH"),
                "`{line}` cannot be in the wrapped half — issue it beside the journal mode instead",
            );
        }
        // And the whole is still the whole: nothing was lost on the way out.
        assert!(schema_sql().contains(JOURNAL_MODE_SQL), "the frozen text still carries it");
        assert!(!wrapped.contains(JOURNAL_MODE_SQL), "and the wrapped half no longer does");
    }

    /// Splitting the batch and wrapping half of it changes when the store is durable, and nothing else.
    /// What it is left holding must be the same object for object, and the same declaration for each,
    /// whichever way it was built — which is the whole claim this rests on.
    #[test]
    fn a_store_born_the_split_way_holds_what_one_born_in_one_batch_does() {
        let objects = |split: bool| -> Vec<String> {
            let conn = rusqlite::Connection::open_in_memory().unwrap();
            if split {
                let (apart, wrapped) = genesis_sql();
                conn.execute_batch(apart).unwrap();
                conn.execute_batch(&format!("BEGIN;\n{wrapped}\nCOMMIT;")).unwrap();
            } else {
                conn.execute_batch(&schema_sql()).unwrap();
            }
            let mut q = conn
                .prepare("SELECT type || ' ' || name || ' ' || COALESCE(sql, '') FROM sqlite_master ORDER BY 1")
                .unwrap();
            q.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
        };
        let one_batch = objects(false);
        assert!(!one_batch.is_empty(), "the batch builds something");
        assert_eq!(objects(true), one_batch, "the split way leaves the same store");
    }

    /// The device-local sets are keyed by the task's `INTEGER` id, like everything else the database
    /// holds, so no boundary that crosses them pays for a conversion.
    #[test]
    fn the_device_local_sets_carry_the_tasks_integer_key() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(&schema_sql()).unwrap();
        for table in ["read_receipt", "inbox_archive", "mailbox_notified"] {
            let ty: String = conn
                .query_row(
                    "SELECT type FROM pragma_table_info(?1) WHERE name = 'task_id'",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(ty, "INTEGER", "`{table}` is keyed by the task's integer id");
        }
    }

    /// A store this build writes is integer-keyed throughout; one whose record tables still carry ULID
    /// `TEXT` keys predates the consolidation, and saying so is what lets `open` refuse it instead of
    /// writing a second key space into it.
    #[test]
    fn a_ulid_keyed_store_is_recognised_as_pre_consolidation() {
        let fresh = rusqlite::Connection::open_in_memory().unwrap();
        fresh.execute_batch(&schema_sql()).unwrap();
        assert!(!is_legacy_keyed(&fresh).unwrap(), "a store this build creates is integer-keyed");

        let legacy = rusqlite::Connection::open_in_memory().unwrap();
        legacy.execute_batch("CREATE TABLE task (id TEXT PRIMARY KEY NOT NULL, title TEXT);").unwrap();
        assert!(is_legacy_keyed(&legacy).unwrap(), "a ULID-keyed record table gives it away");
    }
}
