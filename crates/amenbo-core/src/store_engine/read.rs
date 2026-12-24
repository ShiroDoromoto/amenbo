//! SQL read layer over the engine SQLite truth-source.
//!
//! The `task list` grammar is compiled to **indexed SQL** against the [`super::engine::StoreEngine`]
//! read-model tables, with `LIMIT`/`OFFSET` paging (bounded memory).
//!
//! The filter grammar is parsed by [`crate::query::Filter`]; this module only maps an already-parsed
//! [`Filter`] to a `WHERE` clause.
//!
//! Note on the word narrowing — the words go to the **word index** ([`super::search`]), never to the record's own
//! columns: a term matches a normalised copy of the title, the notes, or any live comment body, and the
//! record it belongs to is reached from there. So this module states *which faces belong to which
//! record*, and leaves what a term means — the trigram index above three characters, a scan of the copy
//! below it — to the index.

use std::collections::HashMap;

use chrono::{Duration, NaiveDate};
use rusqlite::Connection;
use rusqlite::OptionalExtension;
use rusqlite::Row;

use super::schema::col;
use super::search;
use super::search::HitFace;
use super::sql::{
    id_union, same, Col, Count, Exists, Expr, IdSet, Int, NotNull, Nullability, Nullable, Pred, Select,
    Slot, Sort, Sql, Table, Text as SqlText, Union,
};
use super::{StoreEngineError, Result, FOLD_CASE};
use crate::model::{ActorKind, AttachmentTarget, DecisionStatus, Priority, TaskStatus};
use crate::query::{AssigneeFilter, DueFilter, Filter, StartFilter};
use crate::view::{ProjectRef, TaskCompact};

/// The task named by `status` has **ended**: it reached one of the two terminals. The single definition
/// of that question, shared with its complement [`still_open`] — between them they carry the `done:`
/// filter, the open-blocker half of `ready:`, [`reserve_blockers`], `blocked_by` / `blocks`, the open
/// counts and the due buckets — so no reading can drift into its own idea of what an ended task is.
///
/// **Closed is not the same question as done** (`AMB-D-397`). Work decided against is over, so it
/// releases what it was blocking and leaves the open counts; what it must never do is join the
/// *completed* ones, which is a separate derivation over `Done` alone ([`crate::model::Task::completed`],
/// the completed count, `completed_today`) and is deliberately not routed through here.
///
/// Bind-free, like [`unsettled_premise`]: the only literals are the store's own enum spellings, grammar
/// rather than data, which keeps the predicate usable as a select item as well as in a `WHERE`.
pub(crate) fn closed<E: Expr<Ty = SqlText>>(status: E) -> Pred {
    let terminals: Vec<String> =
        TaskStatus::CLOSED.iter().map(|s| format!("'{}'", s.as_str())).collect();
    Pred::plain(format!("{} IN ({})", status.to_sql(), terminals.join(", ")))
}

/// The complement of [`closed`] — the task is still work. The two are one definition, so a reading that
/// takes the negative can never come to disagree with the one that takes the positive.
pub(crate) fn still_open<E: Expr<Ty = SqlText>>(status: E) -> Pred {
    !closed(status)
}

/// The premise decision `dc` is **unsettled** — it is still being written, or it is not `decided`, or
/// it is not current because a live decision holds a `supersedes` edge at it (currency is derived from
/// the edges, never a status). The draft arm is the one `AMB-D-918` adds: what says "still being put
/// together" moves off `status` and onto a flag of its own, the shape the task side has carried since
/// `AMB-D-553`, which leaves the status arm catching the one verdict that is not a premise — `rejected`. The single definition every premise read shares — the `ready:` filter, `task_detail`, the task card
/// and [`reserve_blockers`] — so they cannot drift into disagreeing about what blocks a reserve. The
/// premise is named by whatever alias the caller gave it, so the sharing costs no assumption about the
/// query it lands in. It carries no bind values, on purpose: besides riding in a `WHERE`, this predicate
/// is *selected as a column* (the task card reads it back as a bool and splits its links in one pass),
/// and a select item has no placeholders to bind — the only literals in it are the store's own enum
/// spellings, grammar here rather than data, which is exactly what [`Pred::plain`] is for.
fn unsettled_premise(dc: col::decision::Cols) -> Pred {
    Pred::plain(format!("{} <> 0", dc.draft.to_sql()))
        .or(Pred::plain(format!(
            "{} <> '{}'",
            dc.status.to_sql(),
            crate::model::DecisionStatus::Decided.as_str()
        )))
        .or(superseded(dc))
}

/// A live decision holds a `supersedes` edge at `dc` — the whole of what "not current" means (currency
/// is derived from the edges, never a status). Shared by [`unsettled_premise`] (which blocks a reserve
/// on it) and by the reads that project `current` as a column, so the two cannot come to disagree about
/// which decisions are still standing. Bind-free, for the same reason as its callers.
fn superseded(dc: col::decision::Cols) -> Pred {
    const E: col::decision_edge::Cols = col::decision_edge::of("e");
    const S: col::decision::Cols = col::decision::of("s");

    Exists::over(E.table)
        .join(S.table, same(S.id, E.decision_id))
        .filter(same(E.target_decision_id, dc.id))
        .filter(word(E.kind, crate::model::DecisionEdgeKind::Supersedes.as_str()))
        .pred()
}

/// [`superseded`], narrowed to a supersession drawn **after** `since` — the arm that lets the premise-change
/// judgement date a premise that lost currency under a holder (`AMB-D-373`). The edge's own intent column is
/// the only clock there is for it: the superseded row is never rewritten, so nothing on the premise side
/// moved when it stopped being current. Unlike its bind-free sibling this one carries a bind, so it belongs
/// in a `WHERE` and not in a select item.
///
/// An edge whose `drawn_at` is unset reads as older than any `since` (`NULL > ?` is not true) and so stays
/// quiet — the same safe side the rest of the judgement errs on for an undatable premise.
fn superseded_since(dc: col::decision::Cols, since: String) -> Pred {
    const E: col::decision_edge::Cols = col::decision_edge::of("e");
    const S: col::decision::Cols = col::decision::of("s");

    Exists::over(E.table)
        .join(S.table, same(S.id, E.decision_id))
        .filter(same(E.target_decision_id, dc.id))
        .filter(word(E.kind, crate::model::DecisionEdgeKind::Supersedes.as_str()))
        .filter(Pred::cmp(E.drawn_at, ">", since))
        .pred()
}

/// `<col> = '<word>'` — a column against one of the store's own enum spellings, written as a literal
/// rather than a bind: this is grammar, not data, and the places it is needed (a select item, a `JOIN`'s
/// `ON`) have no placeholder to bind. The word comes from the model's `as_str`, so it is not spelled
/// here either.
fn word(col: Col<SqlText, NotNull>, w: &str) -> Pred {
    Pred::plain(format!("{} = '{}'", col.to_sql(), w))
}

/// The first live decision holding a `supersedes` edge at `target`, as a scalar subquery — the reverse
/// view of the edge table (nothing on the premise itself records that it was overturned), and the relink
/// target a `not_ready` names. Shared by [`reserve_blockers`] and [`premise_successor`], so the two
/// cannot come to name different successors for the same premise. Bind-free for the same reason as
/// [`unsettled_premise`]: both callers put it in a place that takes no placeholders (a `LEFT JOIN`'s
/// `ON`, a select item).
fn first_superseder(target: Col<Int, NotNull>) -> String {
    const SE: col::decision_edge::Cols = col::decision_edge::of("se");
    const SD: col::decision::Cols = col::decision::of("sd");

    // A scalar subquery, not an `Exists`: it yields the successor's id, and both callers put it where a
    // value goes. The tables and columns still come from the registry, and the conditions are the same
    // ones `unsettled_premise` asks the edge for.
    let mut sel = Select::new();
    sel.col(SE.decision_id);
    let mut q = Sql::from(&sel, SE.table);
    q.join(SD.table, same(SD.id, SE.decision_id))
        .push_where(Some(
            &same(SE.target_decision_id, target)
                .and(word(SE.kind, crate::model::DecisionEdgeKind::Supersedes.as_str())),
        ))
        .order_by([Sort::by(SE.id)])
        // The `LIMIT` is a literal, not the bound one `Sql::limit` writes: this fragment is spliced
        // where no placeholder can go (a select item, a `LEFT JOIN`'s `ON`), which is the same reason the
        // predicates above are bind-free.
        .push(" LIMIT 1");
    format!("({})", q.text())
}

/// The successor of the premise an edge `e` points at — computed only for a `builds_on` row, so an
/// ordinary supersedes/amends edge costs no extra seek ([`decision_edges`]).
fn premise_successor(e: col::decision_edge::Cols) -> String {
    format!(
        "CASE WHEN {} = '{}' THEN {} END",
        e.kind.to_sql(),
        crate::model::DecisionEdgeKind::BuildsOn.as_str(),
        first_superseder(e.target_decision_id),
    )
}

/// `SELECT <id> FROM <its table> [WHERE …] ORDER BY <id>` — the shape nearly every id lookup here has
/// (an existence probe, a ref resolve, a table's live ids). The table is the id column's **own**
/// ([`Col::table`]), so the projection and the `FROM` cannot name different tables, and the row is read
/// through the slot the projection handed back rather than a counted-off index.
fn select_ids(conn: &Connection, id: Col<Int, NotNull>, pred: Option<&Pred>) -> Result<Vec<i64>> {
    let (sql, slot) = select_ids_sql(id, pred);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let ids = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| slot.get(r))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<i64>>>()
        .map_err(StoreEngineError::from)?;
    Ok(ids)
}

/// The SQL [`select_ids`] runs, and where the id is in its row.
fn select_ids_sql(id: Col<Int, NotNull>, pred: Option<&Pred>) -> (Sql, Slot<i64>) {
    let mut sel = Select::new();
    let slot = sel.col(id);
    let mut sql = Sql::from(&sel, id.table());
    sql.push_where(pred).order_by([Sort::by(id)]);
    (sql, slot)
}

/// The reference resolvers' arm: `reference` names a row by its **key** or by its **exact name**
/// (byte-exact). A reference that is not a decimal key can only hit the name arm — the key arm is
/// given no value to match, rather than a wildcard that would hand back the only row.
fn key_or_name_pred(
    kind: crate::idref::RefKind,
    id: Col<Int, NotNull>,
    name: Col<SqlText, NotNull>,
    reference: &str,
) -> Pred {
    let by_name = Pred::eq(name, reference);
    match crate::ops::parse_id_ref(kind, reference) {
        Some(n) => Pred::eq(id, n).or(by_name),
        None => by_name,
    }
}


/// The first id the predicate matches, in `id` order, or `None` — the shape of every "the live edge /
/// assignment between this pair, if there is one" lookup a mutation makes idempotent. At most one row
/// exists (a UNIQUE index says so); the `LIMIT 1` on an id order pins the pick if a store ever carries
/// two, rather than letting the answer depend on the scan.
fn first_id(conn: &Connection, id: Col<Int, NotNull>, pred: &Pred) -> Result<Option<i64>> {
    let mut sel = Select::new();
    let slot = sel.col(id);
    let mut sql = Sql::from(&sel, id.table());
    sql.push_where(Some(pred)).order_by([Sort::by(id)]).limit(1);
    conn.query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| slot.get(r))
        .optional()
        .map_err(StoreEngineError::from)
}

/// Whether one row exists — an `EXISTS` over the predicate, which SQLite answers off the index without
/// materialising the row.
fn exists_row(conn: &Connection, id: Col<Int, NotNull>, pred: &Pred) -> Result<bool> {
    let mut sel = Select::new();
    let slot = sel.pred(Exists::over(id.table()).filter(pred.clone()).pred());
    let sql = Sql::select(&sel);
    conn.query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| slot.get(r))
        .map_err(StoreEngineError::from)
}

/// One column of one row, by primary key — `None` when no row carries the id (the column's own
/// nullability is the caller's `V`, straight from the registry).
fn scalar_by_id<C: super::sql::Read + super::sql::Expr + Copy>(
    conn: &Connection,
    id: Col<Int, NotNull>,
    column: C,
    row_id: i64,
) -> Result<Option<C::Out>> {
    let mut sel = Select::new();
    let slot = sel.col(column);
    let pred = Pred::eq(id, row_id);
    let mut sql = Sql::from(&sel, id.table());
    sql.push_where(Some(&pred));
    conn.query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| slot.get(r))
        .optional()
        .map_err(StoreEngineError::from)
}

/// The most ids one statement is asked about by [`Pred::is_in`], each of them a bound value: SQLite takes
/// 32,766 of those in one statement.
pub(crate) const IDS_PER_READ: usize = 10_000;

/// [`scalar_by_id`], of every one of `ids` at once: the column's value by id. An id with no row is not
/// among them, and nothing is read for no ids.
fn scalars_by_ids<C: super::sql::Read + super::sql::Expr + Copy>(
    conn: &Connection,
    id: Col<Int, NotNull>,
    column: C,
    ids: impl IntoIterator<Item = i64>,
) -> Result<HashMap<i64, C::Out>> {
    let ids: Vec<i64> = ids.into_iter().collect();
    let mut found = HashMap::new();
    for some in ids.chunks(IDS_PER_READ) {
        let mut sel = Select::new();
        let (key, value) = (sel.col(id), sel.col(column));
        let mut sql = Sql::from(&sel, id.table());
        sql.push_where(Some(&Pred::is_in(id, some.iter().copied())));
        let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
        let mut rows = stmt.query(rusqlite::params_from_iter(sql.params())).map_err(StoreEngineError::from)?;
        while let Some(r) = rows.next().map_err(StoreEngineError::from)? {
            found.insert(key.get(r)?, value.get(r)?);
        }
    }
    Ok(found)
}

/// A `task list` query against the SQLite truth-source. Mirrors [`crate::query::ListParams`] plus
/// `LIMIT`/`OFFSET` — the page is cut by the query itself, not by the caller.
pub struct TaskQuery<'a> {
    /// How far this read may see. There is no default: every caller names it, so a surface that reads
    /// tasks straight off the engine — the GUI's task page does — cannot forget to declare its reach and
    /// be handed every project. A closed reach narrows the rows here too, so the guard does not depend on
    /// the caller having gone through [`crate::query::list`].
    pub reach: crate::reach::Reach,
    /// Restrict to tasks placed in this project (exact id).
    pub project_id: Option<i64>,
    /// Already-parsed filter (the grammar lives in [`crate::query::Filter`]).
    pub filter: &'a Filter,
    /// Only these tasks, on top of the filter — what a word search found. `None` = no such narrowing;
    /// an **empty** slice is a search that found nothing, and matches nothing. Any number of ids may be
    /// given: they are bound as one value.
    pub ids: Option<&'a [i64]>,
    /// Only the tasks these words match, on top of the filter and `ids`: every word, each on any face of
    /// the task. `None` or blank = no such narrowing. Unlike [`Filter::text`], it lets `pin` in beside what it
    /// finds.
    pub text: Option<&'a str>,
    /// The task named by its number: let in beside `ids` and `text`, and put first in a page of ids, or in
    /// its day ([`first_tasks_by_due_day`]), whatever the sort. The reach, the project and the filter hold it
    /// like any other task, and without `ids` or `text` it changes the order alone.
    pub pin: Option<i64>,
    /// Sort key: `order|due|priority|created|title`, optional leading `-` for descending.
    pub sort: &'a str,
    /// Today (referent of the relative `due:` filters), supplied by the caller.
    pub today: NaiveDate,
    /// Now, which a start or deadline at an instant is held to by `ready:`, `start:` and `due:` (`AMB-D-1082`),
    /// supplied by the caller.
    pub now: crate::time::Timestamp,
    /// Page size; `None` = no limit (all rows from `offset`).
    pub limit: Option<usize>,
    /// Rows to skip; `None` = 0.
    pub offset: Option<usize>,
}

/// One page of a task-list query: the total match count (before paging) and the page of ids in
/// sort order.
pub struct TaskPage {
    pub total_matched: usize,
    pub ids: Vec<i64>,
}

/// Run a `task list` query against the read-model: filter → indexed `WHERE`, sort → `ORDER BY`,
/// page → `LIMIT`/`OFFSET`. Returns the ordered page of task ids plus the total match count.
/// How many tasks `q` matches, and the earliest start among them — one row, no ids. Fed the caller's
/// own query with `ready:` dropped and `start:future` put in its place, this answers "what is my empty
/// mailbox not showing me, and when does the first of it arrive".
///
/// It is a separate read rather than a page the caller counts because the answer is two numbers: paging
/// would carry every waiting row back to compute a minimum, and the whole point is that this runs on the
/// empty-result path where nothing was worth carrying. `None` when nothing is waiting — a store with no
/// waiting task has no earliest start, and `Some(0)` would be a count with a start that does not exist.
///
/// A start is `start_on` or `start_at` (`AMB-D-1082`), and each column has its own minimum. The two are
/// weighed here rather than in SQL: a day starts at the moment it begins for the reader
/// ([`crate::time::local_day_start_utc`]), and an instant is its own moment.
pub fn waiting_on_start(conn: &Connection, q: &TaskQuery) -> Result<Option<(usize, crate::model::Schedule)>> {
    use crate::model::Schedule;
    let started = std::time::Instant::now();
    let scope = [q.reach.project(), q.project_id]
        .into_iter()
        .flatten()
        .map(|pid| Pred::eq(T.project_id, pid));
    let pred = Pred::all(scope.chain(filter_preds(q)));

    let mut sel = Select::new();
    let count = sel.count_all();
    // Aggregates over a filtered set: the registry cannot type them, and over no rows `MIN` answers NULL
    // rather than nothing — which is exactly the "nothing is waiting" case. `NULLIF` keeps the
    // not-yet-written `''` from being the smallest value of a column.
    let min_on = sel.expr::<Option<String>>(format!("MIN(NULLIF({}, ''))", T.start_on.to_sql()));
    let min_at = sel.expr::<Option<String>>(format!("MIN(NULLIF({}, ''))", T.start_at.to_sql()));
    let mut sql = Sql::from(&sel, T.table);
    sql.push_where(pred.as_ref());

    let (count, min_on, min_at) = conn
        .query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| {
            Ok((count.get(r)?, min_on.get(r)?, min_at.get(r)?))
        })
        .map_err(StoreEngineError::from)?;
    // A count-only read: it hands back three aggregates and no rows, so the complexity ratio a page is
    // judged by does not apply and the time budget is the whole judgement (as in `list_task_ids`).
    crate::perf::record_count_query("engine.waiting_on_start", count.max(0) as usize, started.elapsed());
    let day = min_on.as_deref().and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
    let at = min_at.as_deref().and_then(crate::time::Timestamp::parse_rfc3339);
    let earliest = match (day, at) {
        (Some(d), Some(t)) if t < crate::time::local_day_start_utc(d) => Schedule::At(t),
        (Some(d), _) => Schedule::Day(d),
        (None, Some(t)) => Schedule::At(t),
        (None, None) => return Ok(None),
    };
    Ok((count > 0).then_some((count as usize, earliest)))
}

/// How many tasks `q` matches — one count, no ids. What an empty `ready:yes` mailbox says beside the
/// start-day queue: fed the caller's own query with `ready:` dropped and `waiting_on_values:yes` in its
/// place, it is how many tasks a value still to be closed is holding back (`AMB-D-990`).
pub fn task_count(conn: &Connection, q: &TaskQuery) -> Result<usize> {
    let started = std::time::Instant::now();
    let scope = [q.reach.project(), q.project_id]
        .into_iter()
        .flatten()
        .map(|pid| Pred::eq(T.project_id, pid));
    let pred = Pred::all(scope.chain(filter_preds(q)));

    let mut sel = Select::new();
    let count = sel.count_all();
    let mut sql = from_tasks(&sel, q);
    sql.push_where(pred.as_ref());
    let count = conn
        .query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| count.get(r))
        .map_err(StoreEngineError::from)?;
    crate::perf::record_count_query("engine.task_count", count.max(0) as usize, started.elapsed());
    Ok(count.max(0) as usize)
}

/// **The first and the last day a task `q` matches is due** — `None` when none of them has a deadline.
/// It covers every match, not a page: `q.sort`, `q.limit` and `q.offset` are not read.
///
/// A deadline is `due_on` or `due_at` (`AMB-D-1082`), and the two columns are never compared with each
/// other as text: each gives its own ends, and an instant counts as the reader's day it falls on.
pub fn due_span(conn: &Connection, q: &TaskQuery) -> Result<Option<(NaiveDate, NaiveDate)>> {
    let started = std::time::Instant::now();
    let scope = [q.reach.project(), q.project_id]
        .into_iter()
        .flatten()
        .map(|pid| Pred::eq(T.project_id, pid));
    let pred = Pred::all(scope.chain(filter_preds(q)));

    let mut sel = Select::new();
    let count = sel.count_all();
    // `NULLIF` keeps the not-yet-written `''` from being the smallest value of a column; over no deadline
    // at all each end is NULL.
    let mut end = |of: &str, col: String| sel.expr::<Option<String>>(format!("{of}(NULLIF({col}, ''))"));
    let on = [end("MIN", T.due_on.to_sql()), end("MAX", T.due_on.to_sql())];
    let at = [end("MIN", T.due_at.to_sql()), end("MAX", T.due_at.to_sql())];
    let mut sql = from_tasks(&sel, q);
    sql.push_where(pred.as_ref());

    let (count, on, at) = conn
        .query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| {
            Ok((count.get(r)?, [on[0].get(r)?, on[1].get(r)?], [at[0].get(r)?, at[1].get(r)?]))
        })
        .map_err(StoreEngineError::from)?;
    crate::perf::record_count_query("engine.due_span", count.max(0) as usize, started.elapsed());
    let on = on.iter().flatten().filter_map(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
    let at = at.iter().flatten().filter_map(|t| crate::time::Timestamp::parse_rfc3339(t)).map(|t| t.local_date());
    let days: Vec<NaiveDate> = on.chain(at).collect();
    Ok(days.iter().min().copied().zip(days.iter().max().copied()))
}

/// **Whether `q` matches any task at all** — one id read, with no count and no order. For a caller
/// that asks the same question again and again and only needs a yes: a page would count every match
/// and sort them to hand back the first. `q.sort`, `q.limit` and `q.offset` are not read.
pub fn any_task(conn: &Connection, q: &TaskQuery) -> Result<bool> {
    let started = std::time::Instant::now();
    let scope = [q.reach.project(), q.project_id]
        .into_iter()
        .flatten()
        .map(|pid| Pred::eq(T.project_id, pid));
    let pred = Pred::all(scope.chain(filter_preds(q)));

    let mut sel = Select::new();
    let id = sel.col(T.id);
    let mut sql = from_tasks(&sel, q);
    sql.push_where(pred.as_ref()).limit(1);
    let found = conn
        .query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| id.get(r))
        .optional()
        .map_err(StoreEngineError::from)?
        .is_some();
    crate::perf::record_query("engine.any_task", usize::from(found), usize::from(found), started.elapsed());
    Ok(found)
}

/// **`SELECT <list> FROM task t`**, for a read of the tasks `q` matches.
///
/// A search by project, status and role names its index. The store keeps no statistics, so SQLite guesses
/// that a project holds about ten tasks, and that seeking each pair of status and role costs more than
/// reading all ten: with two roles it goes over every task of the project, closed ones included
/// (`AMB-D-1282`). The project is asked for too, so the index always serves the read.
fn from_tasks(sel: &Select, q: &TaskQuery) -> Sql {
    let mut sql = Sql::from(sel, T.table);
    let in_a_project = q.reach.project().or(q.project_id).or(q.filter.project_id).is_some();
    if in_a_project && q.filter.status.is_some() && q.filter.roles.is_some() {
        sql.push(" INDEXED BY task_by_project_status_role");
    }
    sql
}

pub fn list_task_ids(conn: &Connection, q: &TaskQuery) -> Result<TaskPage> {
    let started = std::time::Instant::now();

    // The reach comes first: a closed one (an AI) sees its bound project's rows and nothing else, whatever
    // scope the caller asked for. `query::list` already refuses an out-of-reach scope outright — this is
    // the floor under the surfaces that do not go through it.
    //
    // Scoping by the *params* project (not the filter) follows: the task's own placement must match
    // (placement is task-held). Mirrors `query::list`'s task-column pre-filter.
    //
    // Nothing is filtered out by default: a row that exists is live, so an unfiltered list carries no
    // `WHERE` at all rather than a tautological one — hence `Option`.
    let scope = [q.reach.project(), q.project_id]
        .into_iter()
        .flatten()
        .map(|pid| Pred::eq(T.project_id, pid));
    let pred = Pred::all(scope.chain(filter_preds(q)));

    // The same predicate value serves both statements — the count and the page cannot come to disagree
    // about what they are asking, and neither can bind a value the other's fragment expects.
    let mut counted = Select::new();
    let matched = counted.count_all();
    let mut count = from_tasks(&counted, q);
    count.push_where(pred.as_ref());

    // Total before paging (parity: `query::list.total_matched`).
    let total: usize = conn
        .query_row(count.text(), rusqlite::params_from_iter(count.params()), |r| matched.get(r))
        .map_err(StoreEngineError::from)? as usize;

    let ids = page_ids(conn, q, pred.as_ref())?;

    // perf: even for index-served SQL, a `total` (the match count before paging) far above the number of
    // rows the page hands back says the whole match set is being counted to produce one page — O(matched).
    // scanned = total_matched, returned = the page's row count. A `limit 0` read is the exception: it is a
    // **count-only read** (a badge count and the like) that wants nothing but the total, so returned = 0 is
    // the design. The complexity ratio is a detector of wasted paging and therefore meaningless for a count
    // — counting N rows always looks like a ratio of N, which would false-positive — so a count-only read
    // drops the ratio and is held to the time budget alone.
    if q.limit == Some(0) {
        crate::perf::record_count_query("engine.list_task_ids", total, started.elapsed());
    } else {
        crate::perf::record_query("engine.list_task_ids", total, ids.len(), started.elapsed());
    }
    Ok(TaskPage { total_matched: total, ids })
}

/// **The page of [`list_task_ids`] without its total** — the ids alone, in sort order, and nothing
/// counted. For a caller that reads on page by page and never says how many there are: the count goes
/// over every match, and would be paid again for each page.
pub fn task_ids(conn: &Connection, q: &TaskQuery) -> Result<Vec<i64>> {
    let started = std::time::Instant::now();
    let scope = [q.reach.project(), q.project_id]
        .into_iter()
        .flatten()
        .map(|pid| Pred::eq(T.project_id, pid));
    let pred = Pred::all(scope.chain(filter_preds(q)));
    let ids = page_ids(conn, q, pred.as_ref())?;
    crate::perf::record_query("engine.task_ids", ids.len(), ids.len(), started.elapsed());
    Ok(ids)
}

/// The ids of the tasks `pred` matches, in the order and the page `q` asks for. `LIMIT -1` = no limit;
/// `OFFSET` skips. The pinned task comes before the sort, and so before the page is cut: it is on the
/// first page and on no other.
fn page_ids(conn: &Connection, q: &TaskQuery, pred: Option<&Pred>) -> Result<Vec<i64>> {
    let mut sel = Select::new();
    let id = sel.col(T.id);
    let mut page = from_tasks(&sel, q);
    page.push_where(pred)
        .order_by(pinned_first(q.pin, T.id).into_iter().chain(order_by(q.sort)?))
        .limit(q.limit.map(|n| n as i64).unwrap_or(-1))
        .offset(q.offset.unwrap_or(0) as i64);

    let mut stmt = conn.prepare(page.text()).map_err(StoreEngineError::from)?;
    let ids = stmt
        .query_map(rusqlite::params_from_iter(page.params()), |r| id.get(r))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<i64>>>()
        .map_err(StoreEngineError::from)?;
    Ok(ids)
}

/// The key that puts the pinned record ahead of the sort, when a query pins one.
fn pinned_first(pin: Option<i64>, id: Col<Int, NotNull>) -> Option<Sort> {
    pin.map(|pin| Sort::expr(format!("{} = {pin}", id.to_sql())).desc())
}

/// `<col>` is one of `ids`, bound as one value however many there are: an `IN (?, …)` fails past SQLite's
/// limit on variables. No ids matches nothing.
fn among<N: Nullability>(col: Col<Int, N>, ids: &[i64]) -> Pred {
    Pred::raw(
        format!("{} IN (SELECT value FROM json_each(?))", col.to_sql()),
        vec![serde_json::Value::from(ids).to_string().into()],
    )
}

/// The narrowing a query's `ids`, `text` and `pin` make: the records that are among `ids` and match every
/// word of `text`, and the pinned one beside them. `matches` says how one word reaches a record of the side
/// asked. `None` without ids or words — a pin alone narrows nothing.
fn found_or_pinned(
    id: Col<Int, NotNull>,
    ids: Option<&[i64]>,
    text: Option<&str>,
    matches: fn(search::Term<'_>) -> Pred,
    pin: Option<i64>,
) -> Option<Pred> {
    let words = search::terms(text.unwrap_or_default());
    let worded = words.iter().map(|word| matches(search::Term::Inline(word)));
    let found = Pred::all(ids.map(|ids| among(id, ids)).into_iter().chain(worded))?;
    Some(match pin {
        Some(pin) => found.or(Pred::eq(id, pin)),
        None => found,
    })
}

/// How many days [`first_tasks_by_due_day`] answers for at once — the six weeks a month's grid can draw.
pub const DUE_DAYS_MAX: i64 = 42;
/// How many tasks of one day [`first_tasks_by_due_day`] names.
pub const DUE_DAY_FIRST: i64 = 3;

/// **The tasks due on one day a query matches** ([`first_tasks_by_due_day`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DayTasks {
    /// The reader's day they are due on.
    pub day: NaiveDate,
    /// How many there are.
    pub total: usize,
    /// The first of them, at most [`DUE_DAY_FIRST`]: the pinned task, then the query's order.
    pub first: Vec<i64>,
}

/// The day a task is due, as the reader's calendar has it: `due_on` as written, `due_at` on the local day
/// it falls on (`AMB-D-1082`). Asked only of a task that has a deadline.
struct DueDay;

impl Expr for DueDay {
    type Ty = SqlText;

    fn to_sql(&self) -> String {
        format!(
            "CASE WHEN {at_blank} THEN {on} ELSE date({at}, 'localtime') END",
            at_blank = Pred::is_blank(T.due_at).sql(),
            on = T.due_on.to_sql(),
            at = T.due_at.to_sql(),
        )
    }
}

/// **How many of the tasks `q` matches are due on each day from `from` to `to`, and the first
/// [`DUE_DAY_FIRST`] of each day's** — earliest day first, both ends included. A day with no task is not
/// among the answers. More than [`DUE_DAYS_MAX`] days is refused, so however many tasks match, no more
/// than the two multiplied are read out. `q.limit` and `q.offset` are not read.
pub fn first_tasks_by_due_day(
    conn: &Connection,
    q: &TaskQuery,
    from: NaiveDate,
    to: NaiveDate,
) -> Result<Vec<DayTasks>> {
    let asked = (to - from).num_days() + 1;
    if asked > DUE_DAYS_MAX {
        return Err(StoreEngineError::TooManyDays { asked, max: DUE_DAYS_MAX });
    }
    let started = std::time::Instant::now();
    let scope = [q.reach.project(), q.project_id]
        .into_iter()
        .flatten()
        .map(|pid| Pred::eq(T.project_id, pid));
    let within = due_pred(&DueFilter::Between(from, to), q.today, q.now);
    let pred = Pred::all(scope.chain(filter_preds(q)).chain([within]));

    let day_sql = DueDay.to_sql();
    let mut placed = Select::new();
    placed.col(T.id);
    placed.expr::<String>(format!("{day_sql} AS day"));
    placed.expr::<i64>(format!("COUNT(*) OVER (PARTITION BY {day_sql}) AS total"));
    placed.place_in(DueDay, pinned_first(q.pin, T.id).into_iter().chain(order_by(q.sort)?), "place");
    let mut inner = from_tasks(&placed, q);
    inner.push_where(pred.as_ref());

    const G: col::task::Cols = col::task::of("g");
    let mut sel = Select::new();
    let (id, day, total) = (sel.col(G.id), sel.expr::<String>("g.day"), sel.expr::<i64>("g.total"));
    let mut page = Sql::from_sub(&sel, &inner, "g");
    page.push(" WHERE g.place <= ")
        .bind(DUE_DAY_FIRST)
        .order_by([Sort::expr("g.day"), Sort::expr("g.place")]);

    let mut stmt = conn.prepare(page.text()).map_err(StoreEngineError::from)?;
    let mut rows = stmt.query(rusqlite::params_from_iter(page.params())).map_err(StoreEngineError::from)?;
    let mut days: Vec<DayTasks> = Vec::new();
    while let Some(r) = rows.next().map_err(StoreEngineError::from)? {
        let written = day.get(r)?;
        let Ok(day) = NaiveDate::parse_from_str(&written, "%Y-%m-%d") else { continue };
        if days.last().is_none_or(|d| d.day != day) {
            days.push(DayTasks { day, total: total.get(r)?.max(0) as usize, first: Vec::new() });
        }
        if let Some(d) = days.last_mut() {
            d.first.push(id.get(r)?);
        }
    }

    let matched: usize = days.iter().map(|d| d.total).sum();
    crate::perf::record_count_query("engine.first_tasks_by_due_day", matched, started.elapsed());
    Ok(days)
}

/// **The tasks of one role a query matches** ([`first_tasks_by_role`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoleTasks {
    /// How many there are.
    pub total: usize,
    /// The first of them in the query's order, each with its title.
    pub first: Vec<(i64, String)>,
}

/// **How many tasks of each role `q` matches, and the first `first` of each role's in the order `q` asks
/// for** — every role in one count and one read, so many roles cost the statements one does. `q` names
/// the roles ([`Filter::roles`]); one with no task is not among the answers. `q.limit` and `q.offset` are
/// not read, and `q.pin` is not put first.
pub fn first_tasks_by_role(conn: &Connection, q: &TaskQuery, first: usize) -> Result<HashMap<i64, RoleTasks>> {
    debug_assert!(q.filter.roles.is_some(), "the roles the tasks are read for are named");
    let started = std::time::Instant::now();
    let scope = [q.reach.project(), q.project_id]
        .into_iter()
        .flatten()
        .map(|pid| Pred::eq(T.project_id, pid));
    let pred = Pred::all(scope.chain(filter_preds(q)));
    let mut found: HashMap<i64, RoleTasks> = HashMap::new();

    // Present by the WHERE: a task with no role is of none of the roles named.
    let mut counted = Select::new();
    let (matched, role) = (counted.count_all(), counted.col(T.role_id.required()));
    let mut count = from_tasks(&counted, q);
    count.push_where(pred.as_ref()).group_by([T.role_id.to_sql()]);
    let mut stmt = conn.prepare(count.text()).map_err(StoreEngineError::from)?;
    let mut rows = stmt.query(rusqlite::params_from_iter(count.params())).map_err(StoreEngineError::from)?;
    while let Some(r) = rows.next().map_err(StoreEngineError::from)? {
        found.entry(role.get(r)?).or_default().total = matched.get(r)?.max(0) as usize;
    }

    const G: col::task::Cols = col::task::of("g");
    const PLACE: &str = "place";
    let mut placed = Select::new();
    placed.col(T.id);
    placed.col(T.role_id);
    placed.col(T.title);
    placed.place_in(T.role_id, order_by(q.sort)?, PLACE);
    let mut inner = from_tasks(&placed, q);
    inner.push_where(pred.as_ref());
    let mut sel = Select::new();
    let (id, role, title) = (sel.col(G.id), sel.col(G.role_id.required()), sel.col(G.title));
    let mut page = Sql::from_sub(&sel, &inner, "g");
    page.push(format!(" WHERE g.{PLACE} <= "))
        .bind(first as i64)
        .order_by([Sort::by(G.role_id), Sort::expr(format!("g.{PLACE}"))]);
    let mut stmt = conn.prepare(page.text()).map_err(StoreEngineError::from)?;
    let mut rows = stmt.query(rusqlite::params_from_iter(page.params())).map_err(StoreEngineError::from)?;
    while let Some(r) = rows.next().map_err(StoreEngineError::from)? {
        found.entry(role.get(r)?).or_default().first.push((id.get(r)?, title.get(r)?));
    }

    let total: usize = found.values().map(|tasks| tasks.total).sum();
    crate::perf::record_count_query("engine.first_tasks_by_role", total, started.elapsed());
    Ok(found)
}

/// **Every task `q` matches, each with the role it is worked under**, in the order `q` asks for.
/// `q.limit` and `q.offset` are not read, and `q.pin` is not put first.
pub fn task_ids_and_roles(conn: &Connection, q: &TaskQuery) -> Result<Vec<(i64, Option<i64>)>> {
    let started = std::time::Instant::now();
    let scope = [q.reach.project(), q.project_id]
        .into_iter()
        .flatten()
        .map(|pid| Pred::eq(T.project_id, pid));
    let pred = Pred::all(scope.chain(filter_preds(q)));

    let mut sel = Select::new();
    let (id, role) = (sel.col(T.id), sel.col(T.role_id));
    let mut sql = from_tasks(&sel, q);
    sql.push_where(pred.as_ref()).order_by(order_by(q.sort)?);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let found = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| Ok((id.get(r)?, role.get(r)?)))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreEngineError::from)?;
    crate::perf::record_query("engine.task_ids_and_roles", found.len(), found.len(), started.elapsed());
    Ok(found)
}

/// How many tasks a page of [`grouped_list_page`] and [`board_column_page`] holds at most.
pub const GROUPED_PAGE: usize = 50;

/// What a grouped page is asked for ([`grouped_list_page`], [`board_column_page`]). It names one project,
/// because `order_key` puts a project's own tasks in order and says nothing between two projects.
#[derive(Clone, Copy)]
pub struct GroupedQuery<'a> {
    /// How far this read may see, as [`TaskQuery::reach`] is.
    pub reach: crate::reach::Reach,
    /// The project whose tasks are read.
    pub project_id: i64,
    /// Already-parsed filter, resolved ([`Filter::resolve`]).
    pub filter: &'a Filter,
    /// Only these tasks, as [`TaskQuery::ids`] is.
    pub ids: Option<&'a [i64]>,
    /// Only the tasks these words match, as [`TaskQuery::text`] is.
    pub text: Option<&'a str>,
    /// The task let in beside `ids` and `text` and put first, as [`TaskQuery::pin`] is.
    pub pin: Option<i64>,
    /// Today, which a start day is held to.
    pub today: NaiveDate,
    /// Now, which a start at an instant is held to.
    pub now: crate::time::Timestamp,
    /// How many tasks the pages before this one held.
    pub offset: usize,
}

impl<'a> GroupedQuery<'a> {
    /// Whether the tasks are filtered or searched. The tasks left may hold only one end of a dependency,
    /// so they are neither gathered into groups nor given with their dependencies.
    fn is_narrowed(&self) -> bool {
        let searched = self.text.is_some_and(|text| !search::terms(text).is_empty());
        !self.filter.is_empty() || self.ids.is_some() || searched || self.pin.is_some()
    }

    /// The same question as the other task reads are asked it.
    fn as_tasks(&self) -> TaskQuery<'a> {
        TaskQuery {
            reach: self.reach,
            project_id: Some(self.project_id),
            filter: self.filter,
            ids: self.ids,
            text: self.text,
            pin: self.pin,
            sort: "order",
            today: self.today,
            now: self.now,
            limit: None,
            offset: None,
        }
    }
}

/// One dependency between two tasks: `task_id` waits on `blocked_by_id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DependencyEnds {
    pub task_id: i64,
    pub blocked_by_id: i64,
}

/// One page of tasks laid out in groups ([`grouped_list_page`], [`board_column_page`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GroupedPage {
    /// The tasks, in the order they are shown.
    pub ids: Vec<i64>,
    /// The dependencies inside the groups with at least one end among `ids`; the other end may be on
    /// another page. The list gives every one of them, and a board's column a bounded number
    /// ([`board_column_page`]). Empty where the query is narrowed.
    pub dependencies: Vec<DependencyEnds>,
}

/// A column of the board that holds open tasks, all of one status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoardColumn {
    Todo,
    InProgress,
    Blocked,
}

impl BoardColumn {
    /// The status of the tasks in the column.
    pub fn status(self) -> TaskStatus {
        match self {
            BoardColumn::Todo => TaskStatus::Todo,
            BoardColumn::InProgress => TaskStatus::InProgress,
            BoardColumn::Blocked => TaskStatus::Blocked,
        }
    }
}

/// One page of a board's column, and how many tasks the column holds ([`board_column_page`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoardColumnPage {
    pub page: GroupedPage,
    /// Every task of the column the query matches, on this page or not.
    pub total: usize,
}

/// Which of a project's tasks a grouped page lays out.
#[derive(Clone, Copy, PartialEq, Eq)]
enum GroupedLayout {
    /// Every task: the open ones in groups, newest first, and the closed ones after them.
    List,
    /// The tasks of one column of the board in groups, oldest first.
    Column(BoardColumn),
}

impl GroupedLayout {
    /// `t` is a task the groups are made of. The statuses are listed rather than said as
    /// [`still_open`], so that an index on the status can seek them.
    fn groups(self, t: col::task::Cols, project_id: i64) -> Pred {
        let in_project = Pred::eq(t.project_id, project_id);
        in_project.and(match self {
            GroupedLayout::List => {
                Pred::is_in(t.status, TaskStatus::ALL.iter().filter(|s| !s.is_closed()).map(|s| s.as_str()))
            }
            GroupedLayout::Column(column) => Pred::eq(t.status, column.status().as_str()),
        })
    }

    /// `t` is a task the layout holds, in a group or not.
    fn holds(self, t: col::task::Cols, project_id: i64) -> Pred {
        match self {
            GroupedLayout::List => Pred::eq(t.project_id, project_id),
            GroupedLayout::Column(_) => self.groups(t, project_id),
        }
    }

    /// How high an open task stands, as an `ORDER BY` term: the ready ones first, and in the `todo` column
    /// a person's ahead of the other ready ones. A task that is not ready stands no higher for its assignee.
    fn standing(self, not_ready: &Pred) -> Sql {
        let mut rank = Sql::default();
        if self == GroupedLayout::Column(BoardColumn::Todo) {
            rank.push("CASE WHEN ").push_pred(not_ready);
            rank.push(" THEN 2 WHEN ").push_pred(&a_persons()).push(" THEN 0 ELSE 1 END");
        } else {
            rank.push_pred(not_ready);
        }
        rank
    }

    /// The `ORDER BY` two tasks of the same standing are put in. `order_key` is read bare, so that an
    /// index can serve the order.
    fn order(self) -> String {
        let dir = match self {
            GroupedLayout::List => " DESC",
            GroupedLayout::Column(_) => "",
        };
        format!("{}{dir}, {}{dir}", T.order_key.to_sql(), T.id.to_sql())
    }
}

/// **One page of a project's tasks, with those tied by dependencies kept together**, at most
/// [`GROUPED_PAGE`] of them.
///
/// The open tasks come in groups: the tasks tied to one another, directly or through others, with nothing
/// else in between, each below every task it waits on. A group stands where the highest of its tasks that
/// wait on none stands: those that are ready first, then the others, newest first within each. The closed
/// tasks follow, newest first and in no group.
///
/// A narrowed query ([`GroupedQuery`]) makes no groups: the ready tasks, the other open ones and the closed
/// ones, newest first within each.
pub fn grouped_list_page(conn: &Connection, q: &GroupedQuery) -> Result<GroupedPage> {
    grouped_page(conn, q, GroupedLayout::List, "engine.grouped_list_page")
}

/// **One page of a column of a project's board, with the tasks tied by dependencies kept together**, at most
/// [`GROUPED_PAGE`] of them, and how many tasks the column holds.
///
/// As [`grouped_list_page`], but oldest first, and with the tasks of the column alone: one that waits only on
/// a task in another column has nothing above it here. In the `todo` column a person's ready tasks come
/// before the other ready ones; in the others no task is ready, and only the order is left.
///
/// Any number of tasks may wait on one, so the dependencies are bounded too: those between two tasks of the
/// page, and for each task one going up off the page and one going down off it, where there are any. A
/// group is unbroken, so that says how far on the page a group cut by its edge reaches.
pub fn board_column_page(conn: &Connection, q: &GroupedQuery, column: BoardColumn) -> Result<BoardColumnPage> {
    if !q.reach.allows(Some(q.project_id)) {
        return Ok(BoardColumnPage::default());
    }
    let layout = GroupedLayout::Column(column);
    let page = grouped_page(conn, q, layout, "engine.board_column_page")?;

    let started = std::time::Instant::now();
    let tasks = q.as_tasks();
    let mut sel = Select::new();
    let count = sel.count_all();
    let mut sql = from_tasks(&sel, &tasks);
    sql.push_where(Some(&matched(&tasks, layout, q.project_id)));
    let total = conn
        .query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| count.get(r))
        .map_err(StoreEngineError::from)?
        .max(0) as usize;
    crate::perf::record_count_query("engine.board_column_total", total, started.elapsed());
    Ok(BoardColumnPage { page, total })
}

fn grouped_page(
    conn: &Connection,
    q: &GroupedQuery,
    layout: GroupedLayout,
    label: &'static str,
) -> Result<GroupedPage> {
    let started = std::time::Instant::now();
    if !q.reach.allows(Some(q.project_id)) {
        return Ok(GroupedPage::default());
    }
    let narrowed = q.is_narrowed();
    let sql = if narrowed { narrowed_sql(q, layout) } else { groups_sql(q, layout) };
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let ids = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| r.get(0))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<i64>>>()
        .map_err(StoreEngineError::from)?;
    let within = |t: col::task::Cols| layout.groups(t, q.project_id);
    let dependencies = match layout {
        _ if narrowed => Vec::new(),
        GroupedLayout::List => dependencies_touching(conn, &ids, within)?,
        GroupedLayout::Column(_) => dependencies_bounded(conn, &ids, within)?,
    };
    let read = ids.len() + dependencies.len();
    crate::perf::record_query(label, read, read, started.elapsed());
    Ok(GroupedPage { ids, dependencies })
}

/// The task is not one to start now: it is not `todo`, or something holds it back ([`held_back`]).
fn not_ready(today: NaiveDate, now: crate::time::Timestamp) -> Pred {
    Pred::ne(T.status, TaskStatus::Todo.as_str()).or(held_back(today, now))
}

/// The task is assigned to a person.
fn a_persons() -> Pred {
    Pred::eq(T.assignee_kind, ActorKind::Human.as_str())
}

/// The tasks of `layout` that `tasks` matches.
fn matched(tasks: &TaskQuery, layout: GroupedLayout, project_id: i64) -> Pred {
    filter_preds(tasks).into_iter().fold(layout.holds(T, project_id), Pred::and)
}

/// The page of a narrowed query: every match by its standing, then in the layout's order.
fn narrowed_sql(q: &GroupedQuery, layout: GroupedLayout) -> Sql {
    let tasks = q.as_tasks();
    let pred = matched(&tasks, layout, q.project_id);

    let mut sel = Select::new();
    sel.col(T.id);
    let mut sql = from_tasks(&sel, &tasks);
    sql.push_where(Some(&pred)).push(" ORDER BY ");
    if let Some(pin) = q.pin {
        sql.push(format!("{} = ", T.id.to_sql())).bind(pin).push(" DESC, ");
    }
    sql.push_pred(&closed(T.status))
        .push(", ")
        .push_sql(&layout.standing(&not_ready(q.today, q.now)))
        .push(format!(", {}", layout.order()))
        .limit(GROUPED_PAGE as i64)
        .offset(q.offset as i64);
    sql
}

/// The page of a query that is not narrowed, as one statement made of these steps:
///
/// - `person`, `ready` and `other` are the tasks a group can stand by: those that wait on no task of the
///   layout. Each is cut to as many as the pages up to this one hold. A group has at least the one that
///   places it, so no group past the cut can reach the page, and each step is looked for only when those
///   before it fall short. `person` is a person's ready tasks, apart from the others in the `todo` column
///   alone; the columns no task is ready in have `other` alone.
/// - `tied` goes from each of them over the dependencies, both ways, and `grp` gives every task reached
///   the highest place it was reached from.
/// - `walk` goes down from the tasks that wait on none, and `deep` keeps the longest way to each, which
///   puts a task below everything it waits on.
/// - `ended` is the closed tasks, looked for only when the groups fall short.
///
/// The tables these steps make exist for the length of the statement, so their names and columns are
/// written out; everything of the store's is named through the registry.
fn groups_sql(q: &GroupedQuery, layout: GroupedLayout) -> Sql {
    const S: col::task::Cols = col::task::of("s");
    const P: col::task::Cols = col::task::of("p");
    const D: col::task_dependency::Cols = col::task_dependency::of("d");
    const E: col::task_dependency::Cols = col::task_dependency::of("e");

    let upto = (q.offset + GROUPED_PAGE) as i64;
    let order = layout.order();
    let not_ready = not_ready(q.today, q.now);
    let waits_in_layout = Exists::over(E.table)
        .join(P.table, same(P.id, E.blocked_by_id))
        .filter(same(E.task_id, T.id))
        .filter(layout.groups(P, q.project_id))
        .pred();
    let next = layout.groups(S, q.project_id);

    let todo = GroupedLayout::Column(BoardColumn::Todo);
    let ready = todo.groups(T, q.project_id).and(!not_ready.clone());
    let other = layout.groups(T, q.project_id).and(not_ready.clone()).and(!waits_in_layout.clone());
    let by_order = "task_by_project_status_order";
    let steps = match layout {
        GroupedLayout::List => vec![("ready", by_order, ready), ("other", by_order, other)],
        GroupedLayout::Column(BoardColumn::Todo) => {
            let not_a_persons =
                Pred::is_null(T.assignee_kind).or(Pred::ne(T.assignee_kind, ActorKind::Human.as_str()));
            vec![
                ("person", "task_by_project_status_assignee_order", ready.clone().and(a_persons())),
                ("ready", by_order, ready.and(not_a_persons)),
                ("other", by_order, other),
            ]
        }
        GroupedLayout::Column(BoardColumn::InProgress | BoardColumn::Blocked) => vec![("other", by_order, other)],
    };
    let names: Vec<&str> = steps.iter().map(|step| step.0).collect();

    let mut sql = Sql::new("WITH RECURSIVE ");
    for (at, (name, index, pred)) in steps.iter().enumerate() {
        push_places(&mut sql, name, at as i64 * upto, index, pred, &order, upto, &names[..at]);
        sql.push(", ");
    }

    let placed: Vec<String> = names.iter().map(|name| format!("SELECT id, place FROM {name}")).collect();
    sql.push(format!("tied(id, place) AS ({}", placed.join(" UNION ALL ")));
    for (near, far) in [(D.task_id, D.blocked_by_id), (D.blocked_by_id, D.task_id)] {
        sql.push(format!(
            " UNION SELECT {}, c.place FROM tied c CROSS JOIN {} ON {} = c.id CROSS JOIN {} ON ",
            S.id.to_sql(),
            D.table.to_sql(),
            near.to_sql(),
            S.table.to_sql(),
        ))
        .push_pred(&same(S.id, far))
        .push_where(Some(&next));
    }
    sql.push("), grp(id, place) AS MATERIALIZED (SELECT id, MIN(place) FROM tied GROUP BY id)");

    sql.push(format!(
        ", walk(id, depth) AS (SELECT {id}, 0 FROM grp g CROSS JOIN {} ON {id} = g.id",
        T.table.to_sql(),
        id = T.id.to_sql(),
    ))
    .push_where(Some(&!waits_in_layout));
    // No way down is longer than there are tasks in the groups, so the walk ends even where dependencies go round.
    sql.push(format!(
        " UNION SELECT {}, w.depth + 1 FROM walk w CROSS JOIN {} ON {} = w.id CROSS JOIN {} ON ",
        S.id.to_sql(),
        D.table.to_sql(),
        D.blocked_by_id.to_sql(),
        S.table.to_sql(),
    ))
    .push_pred(&same(S.id, D.task_id))
    .push_where(Some(&next))
    .push(
        " AND w.depth < (SELECT COUNT(*) FROM grp)), \
         deep(id, depth) AS MATERIALIZED (SELECT id, MAX(depth) FROM walk GROUP BY id)",
    );

    if layout == GroupedLayout::List {
        let ended = Pred::eq(T.project_id, q.project_id).and(closed(T.status));
        sql.push(", ");
        let after = names.len() as i64 * upto;
        push_places(&mut sql, "ended", after, "task_by_project_order", &ended, &order, upto, &["grp"]);
    }

    // At one depth the tasks come by their standing. Past the first depth none is ready.
    sql.push(format!(
        " SELECT {id} FROM (SELECT {id} AS id, g.place AS place, w.depth AS depth, ",
        id = T.id.to_sql(),
    ))
    .push_sql(&layout.standing(&not_ready))
    .push(format!(
        " AS standing, {} AS order_key FROM grp g CROSS JOIN deep w ON w.id = g.id CROSS JOIN {} ON {} = g.id",
        T.order_key.to_sql(),
        T.table.to_sql(),
        T.id.to_sql(),
    ));
    if layout == GroupedLayout::List {
        sql.push(" UNION ALL SELECT id, place, 0, 0, NULL FROM ended");
    }
    sql.push(format!(") t ORDER BY t.place, t.depth, t.standing, {order}"))
        .limit(GROUPED_PAGE as i64)
        .offset(q.offset as i64);
    sql
}

/// One step of [`groups_sql`]: `<name>(id, place)`, the first `most` tasks `pred` matches in `order`, each
/// with its place counted on from `after`. With `short_of`, it is empty unless those steps have fewer than
/// `most` rows between them. The index is named because the store keeps no statistics for SQLite to choose it by.
#[allow(clippy::too_many_arguments)]
fn push_places(
    sql: &mut Sql,
    name: &str,
    after: i64,
    index: &str,
    pred: &Pred,
    order: &str,
    most: i64,
    short_of: &[&str],
) {
    let (id, key) = (T.id.to_sql(), T.order_key.to_sql());
    sql.push(format!("{name}(id, place) AS MATERIALIZED (SELECT {id}, "))
        .bind(after)
        .push(format!(" + ROW_NUMBER() OVER (ORDER BY {order}) FROM (SELECT {id}, {key} FROM "));
    if !short_of.is_empty() {
        let held: Vec<String> = short_of.iter().map(|step| format!("(SELECT COUNT(*) FROM {step})")).collect();
        sql.push(format!("(SELECT 1 WHERE {} < ", held.join(" + ")))
            .bind(most)
            .push(") CROSS JOIN ");
    }
    sql.push(format!("{} INDEXED BY {index}", T.table.to_sql()))
        .push_where(Some(pred))
        .push(format!(" ORDER BY {order}"))
        .limit(most)
        .push(") t)");
}

/// The dependencies with at least one end among `ids` and both ends among the tasks `within` holds for, in
/// dependency-`id` order.
fn dependencies_touching(
    conn: &Connection,
    ids: &[i64],
    within: impl Fn(col::task::Cols) -> Pred,
) -> Result<Vec<DependencyEnds>> {
    const D: col::task_dependency::Cols = col::task_dependency::of("d");
    const E: col::task_dependency::Cols = col::task_dependency::of("e");
    const S: col::task::Cols = col::task::of("s");
    const P: col::task::Cols = col::task::of("p");
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut sel = Select::new();
    let (task_id, blocked_by_id) = (sel.col(D.task_id), sel.col(D.blocked_by_id));
    let touching = [E.task_id, E.blocked_by_id]
        .map(|end| IdSet::of(E.table, E.id).filter(Pred::is_in(end, ids.iter().copied())));
    let mut sql = Sql::from(&sel, D.table);
    // `CROSS JOIN` holds SQLite to starting from the page's dependencies. Left to choose, it starts from
    // every task of the project.
    for (t, end) in [(S, D.task_id), (P, D.blocked_by_id)] {
        sql.push(format!(" CROSS JOIN {} ON ", t.table.to_sql())).push_pred(&same(t.id, end));
    }
    sql.push_where(Some(&Pred::is_in_any(D.id, touching).and(within(S)).and(within(P))))
        .order_by([Sort::by(D.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let found = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok(DependencyEnds { task_id: task_id.get(r)?, blocked_by_id: blocked_by_id.get(r)? })
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreEngineError::from)?;
    Ok(found)
}

/// The dependencies a page of a board's column is drawn from, with both ends among the tasks `within` holds
/// for, in dependency-`id` order: those between two of `ids`, and the first of each task's going up and going
/// down off the page. `ids` are among those tasks themselves.
fn dependencies_bounded(
    conn: &Connection,
    ids: &[i64],
    within: impl Fn(col::task::Cols) -> Pred,
) -> Result<Vec<DependencyEnds>> {
    const D: col::task_dependency::Cols = col::task_dependency::of("d");
    const E: col::task_dependency::Cols = col::task_dependency::of("e");
    const S: col::task::Cols = col::task::of("s");
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let on_page = |end| Pred::is_in(end, ids.iter().copied());
    let mut sel = Select::new();
    let (task_id, blocked_by_id) = (sel.col(D.task_id), sel.col(D.blocked_by_id));
    let mut sql = Sql::from(&sel, D.table);
    sql.push(format!(" WHERE {} IN (SELECT {} FROM {}", D.id.to_sql(), E.id.to_sql(), E.table.to_sql()))
        .push_where(Some(&on_page(E.task_id).and(on_page(E.blocked_by_id))));
    for (near, far) in [(E.task_id, E.blocked_by_id), (E.blocked_by_id, E.task_id)] {
        // `CROSS JOIN` holds SQLite to starting from the page's dependencies, as in `dependencies_touching`.
        sql.push(format!(
            " UNION SELECT MIN({}) FROM {} CROSS JOIN {} ON ",
            E.id.to_sql(),
            E.table.to_sql(),
            S.table.to_sql(),
        ))
        .push_pred(&same(S.id, far))
        .push_where(Some(&on_page(near).and(!on_page(far)).and(within(S))))
        .group_by([near.to_sql()]);
    }
    sql.push(")").order_by([Sort::by(D.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let found = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok(DependencyEnds { task_id: task_id.get(r)?, blocked_by_id: blocked_by_id.get(r)? })
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreEngineError::from)?;
    Ok(found)
}

/// The task's columns as the task queries name them: `FROM task t`, so `T.status` **is** `t.status` —
/// generated from the schema registry, so a column that is not in the store is a name that does not
/// compile, and the column's type comes with it.
const T: col::task::Cols = col::task::of("t");
/// The task↔dimension-value link's columns, as [`AxisSelection::pred`]'s subquery aliases them.
const TDV: col::task_dimension_value::Cols = col::task_dimension_value::of("tdv");
/// The decision's side of the same link, aliased the same way (`AMB-D-781`).
const DDV: col::decision_dimension_value::Cols = col::decision_dimension_value::of("ddv");
/// The change feed's columns, and the store's scalars — plain tables, named the same way.
const FEED: col::change_feed::Cols = col::change_feed::ALL;
const META: col::store_meta::Cols = col::store_meta::ALL;

/// The word index's copy, as the subqueries below alias it.
const SD: col::search_doc::Cols = col::search_doc::of("sd");

/// One term of a task's word filter: it matches when the term lands on **any** face of the task — its
/// own title or notes, the body of one of its live comments, a label it was placed on, or the name of
/// something attached to it or to one of those comments.
///
/// Which faces those are is [`search::FACES`]'s to say; whose they are is [`task_word_sets`]'s. The
/// question is asked **where it is written** here; a statement asking it in a dozen places makes the set
/// once at its head instead ([`push_words_cte`]) and asks that, which reaches the record the same ways.
fn task_text_term(term: search::Term<'_>) -> Pred {
    Pred::is_in_any(T.id, task_word_sets(term))
}

/// The six ways a term reaches a task — the sets [`task_text_term`] asks membership of. Two of them are
/// not held on the task at all and are reached by the edge that makes them the task's: a label through
/// the assignment (and, from the value, the axis it is a value of), an attachment through what it hangs
/// off.
///
/// Every arm reaches the task's id **from its own side** — through that side's index
/// (`task_comment_by_task`, `task_dimension_value_by_task`, `attachment_by_target`) and the copy's face
/// key (`search_doc_face`) — and the term is one predicate over the whole set rather than a question put
/// to each candidate task ([`Pred::is_in_any`]). Written the other way, as an `EXISTS` correlated to the
/// task, an arm costs the walk it does times every task considered, whatever order the tables are named
/// in: the arms of a face are not the outer row's to re-derive (`AMB-D-511`).
///
/// What the term itself costs is not the arms' to bound: a [`search::Term`] is a lookup correlated to
/// nothing and hands back membership of what it found (`AMB-D-507`), so the lookup happens once wherever
/// it is written. Which path it took inside — the trigram index or a scan of the copy — is
/// [`search::Term`]'s to decide, and does not change what matching means; so is whether the statement
/// writes the lookup into each of these six arms or made it once at its head and named it, and so is
/// whether the union of the arms is itself written in place or named ([`id_union`]). All three are the
/// caller's call, because only the caller knows how many places ask.
fn task_word_sets(term: search::Term<'_>) -> [IdSet; 6] {
    const TC: col::task_comment::Cols = col::task_comment::of("tc");
    let own = IdSet::of(SD.table, SD.owner_id)
        .filter(Pred::eq(SD.owner_kind, search::DATASET_TASK))
        .filter(term.pred(SD));
    let in_comment = IdSet::of(TC.table, TC.task_id)
        .join(SD.table, on_face(search::DATASET_TASK_COMMENT, TC.id))
        .filter(term.pred(SD));
    // The label the task was placed on, and the axis that label is a value of. The axis is reached
    // through the assignment as well, not on its own: an axis nobody placed this task on is not one of
    // the task's own words.
    let on_value = IdSet::of(TDV.table, TDV.task_id)
        .join(SD.table, on_face(search::DATASET_DIMENSION_VALUE, TDV.value_id))
        .filter(term.pred(SD));
    let on_axis = IdSet::of(TDV.table, TDV.task_id)
        .join(SD.table, on_face(search::DATASET_DIMENSION, TDV.dimension_id))
        .filter(term.pred(SD));
    let attached = attachment_ids(AttachmentTarget::Task, term);
    // What hangs off a comment hangs off the task, by the same reading that puts the comment's own body
    // here: the timeline is the task's, and so is what was pinned to it.
    let attached_to_comment = IdSet::of(TC.table, TC.task_id)
        .join(A.table, hangs_off(AttachmentTarget::TaskComment, TC.id))
        .join(SD.table, on_face(search::DATASET_ATTACHMENT, A.id))
        .filter(term.pred(SD));
    [own, in_comment, on_value, on_axis, attached, attached_to_comment]
}

/// The decision's columns as the decision-side word queries name them: `FROM decision d`. The mirror of
/// [`T`], and the alias [`decision_text_term`] asks its membership of.
const DEC: col::decision::Cols = col::decision::of("d");

/// One term of a decision's word filter — the mirror of [`task_text_term`], reaching the decision's own
/// title and body, the body of one of its live comments, a label it was filed under, and the name of
/// something attached to it or to one of those comments.
fn decision_text_term(term: search::Term<'_>) -> Pred {
    Pred::is_in_any(DEC.id, decision_word_sets(term))
}

/// The six ways a term reaches a decision — the mirror of [`task_word_sets`], arm for arm since a
/// decision is filed under an axis too (`AMB-D-781`), and the same reason for being a list of sets
/// rather than the question over them.
fn decision_word_sets(term: search::Term<'_>) -> [IdSet; 6] {
    const DC: col::decision_comment::Cols = col::decision_comment::of("dc");
    let own = IdSet::of(SD.table, SD.owner_id)
        .filter(Pred::eq(SD.owner_kind, search::DATASET_DECISION))
        .filter(term.pred(SD));
    let in_comment = IdSet::of(DC.table, DC.decision_id)
        .join(SD.table, on_face(search::DATASET_DECISION_COMMENT, DC.id))
        .filter(term.pred(SD));
    // The label the decision was filed under, and the axis that label is a value of — both reached
    // through the assignment, as they are on the task's side, and for the same reason.
    let on_value = IdSet::of(DDV.table, DDV.decision_id)
        .join(SD.table, on_face(search::DATASET_DIMENSION_VALUE, DDV.value_id))
        .filter(term.pred(SD));
    let on_axis = IdSet::of(DDV.table, DDV.decision_id)
        .join(SD.table, on_face(search::DATASET_DIMENSION, DDV.dimension_id))
        .filter(term.pred(SD));
    let attached = attachment_ids(AttachmentTarget::Decision, term);
    let attached_to_comment = IdSet::of(DC.table, DC.decision_id)
        .join(A.table, hangs_off(AttachmentTarget::DecisionComment, DC.id))
        .join(SD.table, on_face(search::DATASET_ATTACHMENT, A.id))
        .filter(term.pred(SD));
    [own, in_comment, on_value, on_axis, attached, attached_to_comment]
}

/// What is attached, as the arms above alias it.
const A: col::attachment::Cols = col::attachment::of("a");

/// The join that reaches the word index's copy of one record's face: `search_doc_face` is keyed on the
/// kind first and the owner second, so both halves belong in the `ON` — a kind alone leaves the seek with
/// every record of that kind to walk.
fn on_face<N: Nullability>(owner_kind: &str, owner: Col<Int, N>) -> Pred {
    Pred::eq(SD.owner_kind, owner_kind).and(same(SD.owner_id, owner))
}

/// The join that reaches what hangs off one record — `attachment_by_target`'s two columns, the same way.
/// Polymorphic, so the kind of the thing hung off is half of the condition.
fn hangs_off<N: Nullability>(target_type: AttachmentTarget, target: Col<Int, N>) -> Pred {
    Pred::eq(A.target_type, target_type.as_str()).and(same(A.target_id, target))
}

/// The ids of the records of `target_type` something attached to them is named by — the filename a blob
/// came in under, or the address a link points at.
///
/// It drives from `attachment`, seeking `attachment_by_target`, and reaches the copy from there: driving
/// from the copy instead would leave the seek with only the face key's leading column.
fn attachment_ids(target_type: AttachmentTarget, term: search::Term<'_>) -> IdSet {
    IdSet::of(A.table, A.target_id)
        .join(SD.table, on_face(search::DATASET_ATTACHMENT, A.id))
        .filter(Pred::eq(A.target_type, target_type.as_str()))
        .filter(term.pred(SD))
}

/// The predicates an already-parsed [`Filter`] stands for — one per filter term, each carrying its own
/// bind values ([`Pred`]), so the caller can `AND` them, negate them or hand them to two statements
/// without anything to keep in step. The ids and the words the query is narrowed to ([`TaskQuery::ids`],
/// [`TaskQuery::text`]) are one more.
///
/// It is also the **only** reading of a task filter. The decision side has two — the predicates below
/// its own heading, and [`crate::query::DecisionFilter::matches`] over a page already read — which is
/// why the arms there name the line they restate. Nothing here has a twin to answer alike, so an arm
/// that reaches for one is pointing at something that does not exist.
fn filter_preds(q: &TaskQuery) -> Vec<Pred> {
    let f = q.filter;
    let mut preds: Vec<Pred> = Vec::new();

    preds.extend(found_or_pinned(T.id, q.ids, q.text, task_text_term, q.pin));
    if let Some(done) = f.done {
        // `done:` asks whether the task is **closed**, not whether it was carried out (`AMB-D-397`): a
        // task decided against is over, so it belongs with `done:true` and must stay out of `done:false`,
        // which is the shape of every mailbox query. What was actually finished is `status:done`.
        preds.push(closed(T.status).negated_if(!done));
    }
    if let Some(statuses) = &f.status {
        // `status:` is an allow-set (a comma-separated any-of): one value means the same as `= ?`, several
        // become an `IN (…)`.
        preds.push(Pred::is_in(T.status, statuses.iter().map(|s| s.as_str())));
    }
    if let Some(due) = &f.due {
        preds.push(due_pred(due, q.today, q.now));
    }
    if let Some(start) = &f.start {
        preds.push(start_pred(start, q.today, q.now));
    }
    if let Some(priorities) = &f.priority {
        preds.push(priority_pred(priorities));
    }
    debug_assert!(f.project_ref.is_none(), "Filter::resolve was not run (`project:` is silently dropped)");
    if let Some(project_id) = f.project_id {
        // `project:` may be written as a key or as a name, but only a resolved id gets this far: a
        // reference that resolves to nothing is an error at the read's entry point (`query::list`), so it
        // can never quietly become an empty result — or every task.
        preds.push(Pred::eq(T.project_id, project_id));
    }
    if let Some(t) = &f.text {
        // The words match over the word index's normalised copy: the task's own faces (title, notes) and
        // the faces of its live comments. Every term must land somewhere on the task — the terms are
        // ANDed, each on any one face — so a two-word text is two predicates, not one.
        for term in search::terms(t) {
            preds.push(task_text_term(search::Term::Inline(&term)));
        }
    }
    if let Some(nf) = &f.number {
        preds.push(number_pred(nf));
    }
    if let Some(assignees) = &f.assignee {
        // An allow-set again: each element names a facet (or its absence) and they OR together, so
        // `assignee:me,me-ai` is what is mine either way round. The parser never leaves the set empty,
        // so the fold always has an arm to start from.
        preds.extend(assignees.iter().map(assignee_pred).reduce(Pred::or));
    }
    if let Some(ai) = f.ai {
        preds.push(ai_pred(ai));
    }
    if let Some(draft) = f.draft {
        // `draft:` — the fourth premise asked for on its own, the way `start:` asks for the third. It is
        // the one premise stored as a column, so it needs no join and no clock.
        preds.push(Pred::eq(T.draft, draft));
    }
    if let Some(ready) = f.ready {
        preds.push(held_back(q.today, q.now).negated_if(ready));
    }
    if let Some(waiting) = f.waiting_on_values {
        // `waiting_on_values:` — the fifth premise asked for on its own (`AMB-D-990`), the way `draft:`
        // asks for the fourth.
        preds.push(waiting_on_order().negated_if(!waiting));
    }
    if let Some(decision) = f.decision {
        preds.push(decision_link_pred(decision));
    }
    if let Some(sha) = &f.commit {
        preds.push(commit_pred(sha));
    }
    if let Some(roles) = &f.roles {
        // Set by the built-in that takes a task, never typed: a task with no role is not among them.
        preds.push(Pred::is_in(T.role_id, roles.iter().copied()));
    }
    preds.extend(dimension_preds(&f.dimensions, TASK_AXIS_LINK, T.id));
    preds
}

/// `due:` — the day keys, read off whichever of `due_on` / `due_at` the task holds (`AMB-D-1082`). Each
/// column compares lexicographically against its own shape (`YYYY-MM-DD`, RFC3339 with `Z`); the two are
/// never compared with each other. A deadline at an instant is cut by the reader's day — the instant
/// that day begins here (`time::local_day_start_utc`), not UTC's midnight — except where the arm is
/// about the deadline having passed: `overdue` takes it the moment `now` goes by, and `today` / `week`
/// then let go of it, so the arms the due warning reads (`overdue`, `today`, a named day) stay disjoint
/// for an instant as they are for a day.
fn due_pred(due: &DueFilter, today: NaiveDate, now: crate::time::Timestamp) -> Pred {
    let day = today.to_string();
    let now = now.to_rfc3339_z();
    let day_start = |d: NaiveDate| crate::time::local_day_start_utc(d).to_rfc3339_z();
    let at = || !Pred::is_blank(T.due_at);
    // An instant from `from` to the end of the reader's day `to`.
    let at_within = |from: String, to: NaiveDate| {
        at().and(Pred::cmp(T.due_at, ">=", from))
            .and(Pred::cmp(T.due_at, "<", day_start(to + Duration::days(1))))
    };
    match due {
        DueFilter::Today => Pred::eq(T.due_on, day).or(at_within(now, today)),
        DueFilter::Overdue => (!Pred::is_blank(T.due_on))
            .and(Pred::cmp(T.due_on, "<", day))
            .or(at().and(Pred::cmp(T.due_at, "<", now))),
        DueFilter::Week => {
            let last = today + Duration::days(7);
            Pred::cmp(T.due_on, ">=", day)
                .and(Pred::cmp(T.due_on, "<=", last.to_string()))
                .or(at_within(now, last))
        }
        DueFilter::None => Pred::is_blank(T.due_on).and(Pred::is_blank(T.due_at)),
        DueFilter::Any => (!Pred::is_blank(T.due_on)).or(at()),
        DueFilter::On(d) => Pred::eq(T.due_on, d.to_string()).or(at_within(day_start(*d), *d)),
        DueFilter::Between(from, to) => Pred::cmp(T.due_on, ">=", from.to_string())
            .and(Pred::cmp(T.due_on, "<=", to.to_string()))
            .or(at_within(day_start(*from), *to)),
    }
}

/// `start:` — the same reading the ready predicate makes ([`held_back`]), said on its own: declared and
/// still ahead is the waiting queue, declared and arrived is startable, blank is nothing declared. A
/// start day is held to today and a start at an instant to `now` (`AMB-D-1082`), not to the day the
/// instant falls on: cut by the day, a start later today would be neither ready nor `start:future`, and
/// the empty mailbox that counts `start:future` would not see it.
fn start_pred(start: &StartFilter, today: NaiveDate, now: crate::time::Timestamp) -> Pred {
    let day = today.to_string();
    let now = now.to_rfc3339_z();
    let on = |op: &str| (!Pred::is_blank(T.start_on)).and(Pred::cmp(T.start_on, op, day.as_str()));
    let at = |op: &str| (!Pred::is_blank(T.start_at)).and(Pred::cmp(T.start_at, op, now.as_str()));
    match start {
        StartFilter::Today => on("<=").or(at("<=")),
        StartFilter::Future => on(">").or(at(">")),
        StartFilter::None => Pred::is_blank(T.start_on).and(Pred::is_blank(T.start_at)),
    }
}

/// `priority:` is an allow-set like `status:`, but with one element the column cannot hold: `none` is the
/// *absence* of a priority, read as blank. So the named values become an `IN (…)` and `none` its own arm,
/// ORed on only when it was asked for. An empty `IN` matches nothing, so a set of `none` alone comes out
/// as the blank arm by itself.
fn priority_pred(priorities: &[Option<Priority>]) -> Pred {
    let named = Pred::is_in(T.priority, priorities.iter().flatten().map(|p| p.as_str()));
    if priorities.contains(&None) {
        named.or(Pred::is_blank(T.priority))
    } else {
        named
    }
}

/// Conversational-number filter (`number:`/`ref:`). A `D-` typed value names a decision, so it matches no
/// task; a bare number / `#n` / `T-n` matches the task id (the id **is** the number). The same reading on
/// the other side is [`crate::query::NumberFilter::matches_decision`], which the decision predicates
/// restate; on this side the number is only ever read here.
fn number_pred(nf: &crate::query::NumberFilter) -> Pred {
    if nf.require_decision == Some(true) {
        Pred::never()
    } else {
        Pred::eq(T.id, nf.number as i64)
    }
}

/// `ai:true|false` is the AI-delegation dimension (`assignee_kind = ai`), independent of the assignee
/// one: `false` keeps what is assigned to a human *and* what is assigned to nobody.
fn ai_pred(ai: bool) -> Pred {
    if ai {
        Pred::eq(T.assignee_kind, ActorKind::Ai.as_str())
    } else {
        Pred::is_null(T.assignee_kind).or(Pred::ne(T.assignee_kind, ActorKind::Ai.as_str()))
    }
}

/// What `ready:` asks, in the held-back direction the caller negates for `ready:yes`.
///
/// This is `crate::view::is_ready` restated in SQL, because a filter cannot ask four booleans of a row it
/// has not read yet. A task is held back by an *open* blocker (a live dependency edge to a live blocker
/// that has not ended), by an *unsettled premise* ([`unsettled_premise`]), by a *start (a day or an
/// instant) that has not arrived*, by a *creation not yet finished*, or by a *value ordered before its
/// own that is not closed* ([`waiting_on_order`]). The reserve guard ([`reserve_blockers`]) reads the same
/// derivations, so the filter and the guard cannot drift apart, and
/// `a_start_day_still_ahead_holds_the_task_back_on_every_read` holds this restatement to the predicate on
/// every arm.
fn held_back(today: NaiveDate, now: crate::time::Timestamp) -> Pred {
    const L: col::decision_task_link::Cols = col::decision_task_link::of("l");
    const DC: col::decision::Cols = col::decision::of("dc");
    const D: col::task_dependency::Cols = col::task_dependency::of("d");
    const B: col::task::Cols = col::task::of("b");

    let premise = Exists::over(L.table)
        .join(DC.table, same(DC.id, L.decision_id))
        .filter(same(L.task_id, T.id))
        .filter(unsettled_premise(DC))
        .pred();

    let open_blocker = Exists::over(D.table)
        .join(B.table, same(B.id, D.blocked_by_id))
        .filter(same(D.task_id, T.id))
        .filter(still_open(B.status))
        .pred();

    // A `start_on` that is set and still ahead of today, or a `start_at` still ahead of now
    // (`AMB-D-1082`). Blank means nothing was declared about when to start, which holds nothing back.
    // Each column compares lexicographically against its own shape (`YYYY-MM-DD`, RFC3339 with `Z`),
    // as everywhere else the read model compares a day or an instant column.
    let not_started = (!Pred::is_blank(T.start_on))
        .and(Pred::cmp(T.start_on, ">", today.to_string().as_str()))
        .or((!Pred::is_blank(T.start_at)).and(Pred::cmp(T.start_at, ">", now.to_rfc3339_z().as_str())));

    // The fourth premise, read straight off the column — the creation has not been finished.
    let still_draft = Pred::eq(T.draft, true);

    open_blocker.or(premise).or(not_started).or(still_draft).or(waiting_on_order())
}

/// The fifth premise (`AMB-D-990`), in SQL: the task holds a value on an axis whose values are stages
/// (`sequential`), and some value ordered before it on that axis is not closed. What `waiting_on_values:`
/// asks on its own, and what [`waiting_on_values`] reads out value by value — the order compared here is
/// the `order_key` the axis is listed by, so "before" means what the person sees above it.
fn waiting_on_order() -> Pred {
    let (link, axis, own, before) = WAITING_ON_ORDER;
    Exists::over(link.table)
        .join(axis.table, same(axis.id, link.dimension_id))
        .join(own.table, same(own.id, link.value_id))
        .join(before.table, same(before.dimension_id, link.dimension_id))
        .filter(same(link.task_id, T.id))
        .filter(waits_on_order(axis, own, before))
        .pred()
}

/// The tables [`waiting_on_order`] and [`waiting_on_values`] walk, aliased once so the two say the same
/// join: the task's assignment, its axis, the value it holds, and a value of the same axis before it.
const WAITING_ON_ORDER: (
    col::task_dimension_value::Cols,
    col::dimension::Cols,
    col::dimension_value::Cols,
    col::dimension_value::Cols,
) = (
    col::task_dimension_value::of("wtv"),
    col::dimension::of("wdm"),
    col::dimension_value::of("wown"),
    col::dimension_value::of("wpre"),
);

/// What makes `before` a value the holder of `own` waits on: the axis says its values are stages, and
/// `before` is ordered ahead of `own` and not closed.
fn waits_on_order(axis: col::dimension::Cols, own: col::dimension_value::Cols, before: col::dimension_value::Cols) -> Pred {
    Pred::eq(axis.sequential, true)
        .and(Pred::eq(before.closed, false))
        .and(Pred::plain(format!("{} < {}", before.order_key.to_sql(), own.order_key.to_sql())))
}

/// The values each of `task_ids` waits on (`AMB-D-990`), by name — axis in the order the project lists
/// its axes, then value in the axis's own order. A task waiting on nothing has no entry. The reasons
/// [`waiting_on_order`] says yes or no to, read the same way.
pub fn waiting_on_values(
    conn: &Connection,
    task_ids: impl IntoIterator<Item = i64>,
) -> Result<HashMap<i64, Vec<crate::view::WaitingOnValue>>> {
    let (link, axis, own, before) = WAITING_ON_ORDER;
    let mut sel = Select::new();
    let (task, axis_id, axis_name, value_name) =
        (sel.col(link.task_id), sel.col(axis.id), sel.col(axis.name), sel.col(before.name));
    let mut sql = Sql::from(&sel, link.table);
    sql.join(axis.table, same(axis.id, link.dimension_id))
        .join(own.table, same(own.id, link.value_id))
        .join(before.table, same(before.dimension_id, link.dimension_id))
        .push_where(Some(&Pred::is_in(link.task_id, task_ids).and(waits_on_order(axis, own, before))))
        .order_by([Sort::by(link.task_id), Sort::by(axis.order_key), Sort::by(before.order_key)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let mut rows = stmt.query(rusqlite::params_from_iter(sql.params())).map_err(StoreEngineError::from)?;
    let mut out: HashMap<i64, Vec<crate::view::WaitingOnValue>> = HashMap::new();
    while let Some(r) = rows.next().map_err(StoreEngineError::from)? {
        out.entry(task.get(r)?)
            .or_default()
            .push(crate::view::WaitingOnValue {
                dimension_id: axis_id.get(r)?,
                axis: axis_name.get(r)?,
                value: value_name.get(r)?,
            });
    }
    Ok(out)
}

/// The `todo` tasks closing `value_id` has just made ready (`AMB-D-990`) — the tasks on the same axis
/// whose own value is ordered after it, now that [`reserve_blockers`] finds nothing to hold them. Read
/// **after** the close has committed, for the reason [`newly_ready_by`] is. An axis whose values are not
/// stages held nobody back, so it releases nobody.
pub fn newly_ready_by_closing(conn: &Connection, value_id: i64) -> Result<Vec<i64>> {
    let (link, axis, own, closed) = WAITING_ON_ORDER;
    let mut sel = Select::new();
    sel.distinct();
    let holder = sel.col(link.task_id);
    let mut sql = Sql::from(&sel, link.table);
    sql.join(axis.table, same(axis.id, link.dimension_id))
        .join(own.table, same(own.id, link.value_id))
        .join(closed.table, same(closed.dimension_id, link.dimension_id))
        .join(T.table, same(T.id, link.task_id))
        .push_where(Some(
            &Pred::eq(closed.id, value_id)
                .and(Pred::eq(axis.sequential, true))
                .and(Pred::eq(T.status, TaskStatus::Todo.as_str()))
                .and(Pred::plain(format!("{} < {}", closed.order_key.to_sql(), own.order_key.to_sql()))),
        ))
        .order_by([Sort::by(link.task_id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let holders = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| holder.get(r))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<i64>>>()
        .map_err(StoreEngineError::from)?;
    let (today, now) = (crate::time::today(), crate::time::Timestamp::now());
    let mut ready = Vec::new();
    for task_id in holders {
        if reserve_blockers(conn, task_id, today, now)?.is_empty() {
            ready.push(task_id);
        }
    }
    Ok(ready)
}

/// `decision:` — tasks a decision links to (live link, live decision), as an EXISTS so it seeks the link
/// index instead of scanning the links per task.
fn decision_link_pred(decision: u32) -> Pred {
    const L: col::decision_task_link::Cols = col::decision_task_link::of("l");
    const DL: col::decision::Cols = col::decision::of("dl");

    Exists::over(L.table)
        .join(DL.table, same(DL.id, L.decision_id))
        .filter(same(L.task_id, T.id))
        .filter(Pred::eq(L.decision_id, i64::from(decision)))
        .pred()
}

/// `commit:` — tasks recording this SHA (the reverse chain git → task), as an EXISTS so it seeks the
/// `task_commit_by_sha` index instead of scanning a task's commits per row (O(result)). The SHA arrives
/// already normalised (the filter parser folds case through the door's `normalize`), so it matches by the
/// bytes it was stored as.
fn commit_pred(sha: &str) -> Pred {
    const TC: col::task_commit::Cols = col::task_commit::of("tc");

    Exists::over(TC.table)
        .filter(same(TC.task_id, T.id))
        .filter(Pred::eq(TC.sha, sha))
        .pred()
}

/// The `dim:` / `time_axis:` tokens as predicates, **one per axis**. Which tokens meet in a predicate is
/// what says how they combine: tokens naming different axes stay apart and so AND, tokens naming the same
/// axis fold into one and so OR (`AMB-D-655`) — the "set of values per axis" the other keys spell with a
/// comma, which a value name cannot borrow because it is the user's own text and may hold one.
///
/// Sameness is judged on the resolved axis ids, not on what was typed: `time_axis:` and the axis's own
/// name are two ways of naming one axis, and an axis name two projects share resolves to both ids alike.
///
/// `link` and `record_id` say which side is being asked — a task's link table and `task.id`, or a
/// decision's and `decision.id`. The folding above is the grammar's, and the grammar is one
/// (`AMB-D-781`), so only the two columns the predicate lands on differ.
fn dimension_preds(
    filters: &[crate::query::DimensionFilter],
    link: AxisLink,
    record_id: Col<Int, NotNull>,
) -> Vec<Pred> {
    let mut axes: Vec<AxisSelection> = Vec::new();
    for f in filters {
        debug_assert!(f.resolved.is_some(), "Filter::resolve was not run (`dim:` is silently dropped)");
        // An unresolved filter names no axis, so it joins no group and selects nothing — never
        // *everything* (the `=none` arm is a `NOT EXISTS`, and dropping it would let the read answer as
        // if the filter were not there).
        let axis_ids = f.resolved.as_ref().map(|r| r.axis_ids.clone());
        let at = axes
            .iter()
            .position(|a| a.axis_ids.is_some() && a.axis_ids == axis_ids)
            .unwrap_or_else(|| {
                axes.push(AxisSelection { axis_ids, value_ids: Vec::new(), unassigned: false });
                axes.len() - 1
            });
        match f.resolved.as_ref().map(|r| &r.value_ids) {
            None => {}
            // `=none` — no live value on the axis. It is an element of the same selection: asking for
            // "bug, or nothing on that axis" is one question about one axis.
            Some(None) => axes[at].unassigned = true,
            Some(Some(ids)) => {
                for id in ids {
                    if !axes[at].value_ids.contains(id) {
                        axes[at].value_ids.push(*id);
                    }
                }
            }
        }
    }
    axes.into_iter().map(|a| a.pred(link, record_id)).collect()
}

/// Where one side's link table names the axis, the value, and the record the row hangs off.
/// `task_dimension_value` and `decision_dimension_value` say the same three things and differ only in
/// that last column, so the selection below is written once and asked of either (`AMB-D-781`).
#[derive(Clone, Copy)]
struct AxisLink {
    table: Table,
    dimension_id: Col<Int, NotNull>,
    value_id: Col<Int, NotNull>,
    /// The link's own reference back to the record — `task_id` on one side, `decision_id` on the other.
    owner_id: Col<Int, NotNull>,
}

const TASK_AXIS_LINK: AxisLink = AxisLink {
    table: TDV.table,
    dimension_id: TDV.dimension_id,
    value_id: TDV.value_id,
    owner_id: TDV.task_id,
};

const DECISION_AXIS_LINK: AxisLink = AxisLink {
    table: DDV.table,
    dimension_id: DDV.dimension_id,
    value_id: DDV.value_id,
    owner_id: DDV.decision_id,
};

/// What one axis was asked for, folded from every token that named it.
struct AxisSelection {
    /// The axis's resolved ids (`None` = the token resolved to no axis at all).
    axis_ids: Option<Vec<i64>>,
    /// The values named across those tokens, deduped — empty when only `=none` was asked for.
    value_ids: Vec<i64>,
    /// Whether `=none` was among them.
    unassigned: bool,
}

impl AxisSelection {
    /// The selection as an EXISTS over the record's own assignment rows. It seeks by the link's
    /// by-record index and matches the axis/value by primary key, so the filter stays O(result) instead
    /// of scanning the link table once per record — and folding an axis's values into one `IN` list
    /// keeps it a single EXISTS however many values were named. Only resolved ids reach here: the read
    /// entry point turned the axis/value names into ids and refused the ones that name nothing, so a
    /// typo is an error rather than a silent zero — or, on the `=none` arm, a silent *everything* (a
    /// `NOT EXISTS` over an axis that does not exist is true of every record). The `dimension_value`
    /// join still matters though the ids are live by construction: an assignment can point at a value
    /// that was deleted, and that assignment must read as *unassigned*.
    fn pred(self, link: AxisLink, record_id: Col<Int, NotNull>) -> Pred {
        let Some(axis_ids) = self.axis_ids else { return Pred::never() };
        const DV: col::dimension_value::Cols = col::dimension_value::of("dv");
        // The axis (and, where values were named, the values) as an `IN` list — one placeholder per id,
        // each carrying its own bind.
        let on_axis = Pred::is_in(link.dimension_id, axis_ids);
        let holds = |inner: Pred| {
            Exists::over(link.table)
                .join(DV.table, same(DV.id, link.value_id))
                .filter(same(link.owner_id, record_id))
                .filter(inner)
                .pred()
        };
        let named = (!self.value_ids.is_empty())
            .then(|| holds(on_axis.clone().and(Pred::is_in(link.value_id, self.value_ids))));
        // `=none` = *no* live value on that axis, so it constrains the axis alone and negates.
        let unassigned = self.unassigned.then(|| !holds(on_axis));
        match (named, unassigned) {
            (Some(named), Some(unassigned)) => named.or(unassigned),
            (Some(named), None) => named,
            (None, Some(unassigned)) => unassigned,
            // Unreachable: a token names a value or `=none`, so an axis that made it into the list
            // carries at least one arm.
            (None, None) => Pred::never(),
        }
    }
}

/// [`filter_preds`]'s twin on the other side: `decision list`'s own keys, said in SQL so a search
/// (`AMB-D-563`) and a page of decisions ([`decision_page`]) can be narrowed by them. `decision list`
/// itself matches them in Rust over the rows it has read ([`crate::query::DecisionFilter::matches`]);
/// these two cut their page in SQL, so they need them as predicates. The two readings must answer alike,
/// which is why each arm below names the line of `matches` it restates.
///
/// `text` is not among them: words are not a filter key on either side (`AMB-D-449`). Where a search is
/// concerned they are the search itself, and a page is given them beside its filter
/// ([`DecisionQuery::text`]).
fn decision_filter_preds(f: &crate::query::DecisionFilter) -> Vec<Pred> {
    let mut preds: Vec<Pred> = Vec::new();

    if let Some(status) = f.status {
        preds.push(Pred::eq(DEC.status, status.as_str()));
    }
    if let Some(want) = f.draft {
        preds.push(Pred::eq(DEC.draft, want));
    }
    if let Some(want) = f.superseded {
        // Currency is the edges' to say, never a column (`AMB-D-410`) — the very predicate the reads that
        // project `current` stand on, so the two cannot disagree about which decisions are still standing.
        preds.push(superseded(DEC).negated_if(!want));
    }
    debug_assert!(
        f.project_ref.is_none(),
        "DecisionFilter::resolve was not run (`project:` is silently dropped)"
    );
    if let Some(project_id) = f.project_id {
        preds.push(Pred::eq(DEC.project_id, project_id));
    }
    if let Some(nf) = &f.number {
        // A `T-` typed value names a task, so it matches no decision; anything else matches the decision
        // id (the id **is** the number). Mirrors `NumberFilter::matches_decision`.
        preds.push(if nf.require_decision == Some(false) {
            Pred::never()
        } else {
            Pred::eq(DEC.id, nf.number as i64)
        });
    }
    // `dim:` / `time_axis:` — the same grammar the task side reads, over the decision's own link
    // (`AMB-D-781`). Mirrors the `dim_hits` line of `matches`, which asks the id set this predicate
    // selects.
    preds.extend(dimension_preds(&f.dimensions, DECISION_AXIS_LINK, DEC.id));
    if let Some(task) = f.task {
        // `task:` — the decisions a task rests on, walked through the link (live link, live task), as an
        // EXISTS so it seeks the link index rather than scanning the links per decision. The mirror of
        // `decision:` on the task side.
        const L: col::decision_task_link::Cols = col::decision_task_link::of("l");
        const TL: col::task::Cols = col::task::of("tl");

        preds.push(
            Exists::over(L.table)
                .join(TL.table, same(TL.id, L.task_id))
                .filter(same(L.decision_id, DEC.id))
                .filter(Pred::eq(L.task_id, i64::from(task)))
                .pred(),
        );
    }
    // Acceptance time, at day granularity with the named day included at each end. The stored instant is
    // UTC text of one fixed width, so the cut is lexicographic — and it has to be the instant the named
    // day begins *here* (`time::local_day_start_utc`), or the day would be UTC's and so the wrong hours
    // everywhere else. A decision never accepted carries no instant and matches neither direction, which
    // `is_not_null` says outright rather than leaving to how NULL compares.
    if let Some(d) = f.decided_after {
        preds.push(Pred::is_not_null(DEC.decided_at).and(Pred::cmp(
            DEC.decided_at,
            ">=",
            crate::time::local_day_start_utc(d).to_rfc3339_z(),
        )));
    }
    if let Some(d) = f.decided_before {
        preds.push(Pred::is_not_null(DEC.decided_at).and(Pred::cmp(
            DEC.decided_at,
            "<",
            crate::time::local_day_start_utc(d + Duration::days(1)).to_rfc3339_z(),
        )));
    }
    preds
}

fn assignee_pred(a: &AssigneeFilter) -> Pred {
    match a {
        AssigneeFilter::None => Pred::is_null(T.assignee_kind),
        AssigneeFilter::Me => Pred::eq(T.assignee_kind, ActorKind::Human.as_str()),
        AssigneeFilter::MeAi => Pred::eq(T.assignee_kind, ActorKind::Ai.as_str()),
    }
}

/// The `priority` rank as an `ORDER BY` term: high → medium → low → none, which is neither the column's
/// storage order nor a comparison the predicate layer has a shape for — a `CASE` over the enum's own
/// words is the one thing here that stays written out (the column it ranks still comes from the
/// registry). Mirrors `view::priority_rank` and [`status_bucket_ids`]'s twin.
fn priority_rank(priority: Col<SqlText, Nullable>) -> String {
    format!(
        "CASE {} WHEN 'high' THEN 0 WHEN 'medium' THEN 1 WHEN 'low' THEN 2 ELSE 255 END",
        priority.to_sql()
    )
}

/// `due_on` / `due_at` as one ascending `ORDER BY` key (`AMB-D-1082`): the reader's day first, and within
/// a day the instants in time order ahead of the day-only deadline, which is the end of that day. The
/// two columns are never compared with each other: each row's key starts with its reader's day, which an
/// instant gets from SQLite's `'localtime'` — the zone this machine is set to, the one
/// [`crate::time::today`] reads. After the day an instant carries its own UTC text, which keeps time order
/// inside the day, and a day carries `~`, which sorts after it. A task with neither column is not given a
/// key here; the caller groups it out first.
fn due_order() -> String {
    format!(
        "CASE WHEN {at_blank} THEN {on} || '~' ELSE date({at}, 'localtime') || {at} END",
        at_blank = Pred::is_blank(T.due_at).sql(),
        on = T.due_on.to_sql(),
        at = T.due_at.to_sql(),
    )
}

/// **Whether `sort` is a key `task list --sort` takes** (`-` for descending included). The one list of
/// keys is [`order_by`]'s, so a caller that stores an order to run later — a task filter's answer — is
/// checked against the same keys the run will be sorted by.
pub fn is_task_sort(sort: &str) -> bool {
    order_by(sort).is_ok()
}

/// Build the `ORDER BY` body for `sort`. Ties break on `id`; a key's `-` reverses that key whole, so every
/// component of it (including any NULLs-grouping term) flips direction together. Every
/// term names its column through the registry, so a
/// sort key cannot outlive the column it sorts by, and the "not written" grouping terms are
/// [`Pred::is_blank`]'s own fragment — the same reading of an unwritten text column the `due:none` filter
/// uses, not a second spelling of it.
///
/// **Several keys may be written, separated by commas** (`priority,created`): tasks the first key
/// leaves level are put in order by the next, and only those every key leaves level by `id`. Each key
/// takes its own `-`, and the `id` tiebreak takes the direction of the last one.
fn order_by(sort: &str) -> Result<Vec<Sort>> {
    let mut keys: Vec<Sort> = Vec::new();
    let mut desc = false;
    for one in sort.split(',') {
        desc = one.starts_with('-');
        keys.extend(order_by_key(one.trim_start_matches('-'))?.into_iter().map(|c| Sort::expr(c).dir(desc)));
    }
    // The direction is the caller's (`-due`), the keys are the registry's — and the `id` tiebreak takes
    // the same direction, so a reversed sort reverses whole.
    keys.push(Sort::by(T.id).dir(desc));
    Ok(keys)
}

/// The `ORDER BY` terms of one key of [`order_by`], ascending.
fn order_by_key(key: &str) -> Result<Vec<String>> {
    Ok(match key {
        // Placement is task-held: sort by the task's own order_key.
        "order" => vec![format!("COALESCE({}, '')", T.order_key.to_sql())],
        // A task with no deadline at all sorts last (ascending); the grouping term flips with `-`.
        "due" => vec![
            Pred::is_blank(T.due_on).and(Pred::is_blank(T.due_at)).sql().to_string(),
            due_order(),
        ],
        "priority" => vec![priority_rank(T.priority)],
        "created" => vec![T.created_at.to_sql()],
        // NULL/empty completed dates sort last (ascending); the grouping term flips with `-`.
        // Mirrors `due` and `crate::query::cmp_opt` (None last). Used by the GUI archive view via
        // `-completed` (most-recently-completed first).
        "completed" => vec![Pred::is_blank(T.completed_at).sql().to_string(), T.completed_at.to_sql()],
        "title" => vec![T.title.to_sql()],
        other => return Err(StoreEngineError::InvalidSort(other.to_string())),
    })
}

/// The subset of decision `ids` that exist in this read-model, by an indexed primary-key lookup. Order
/// is unspecified: the caller re-orders by its input.
pub fn present_decision_ids(conn: &Connection, ids: &[i64]) -> Result<Vec<i64>> {
    const D: col::decision::Cols = col::decision::ALL;
    select_ids(conn, D.id, Some(&Pred::is_in(D.id, ids.iter().copied())))
}

/// One row of the change feed, as a reader sees it: the cursor value, and the instruction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedRow {
    /// The feed's monotonic id — what a reader passes back as "everything after this".
    pub id: i64,
    /// The dataset's stable key (`task`, `decision`, …).
    pub dataset: String,
    /// The changed row's id (the conversational number, which is the primary key).
    pub row_id: i64,
    /// `insert` / `update` / `delete`.
    pub op: String,
}

/// What a reader gets back when it asks the feed for everything after its cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedSlice {
    /// The changes since the cursor, oldest first. `more` says the `limit` cut the page short, so the
    /// reader should come back with the last id it saw.
    Changes { rows: Vec<FeedRow>, more: bool },
    /// **The cursor is gone.** Truncation has removed rows the reader had not seen, so the feed can no
    /// longer say what changed — the reader must reconcile from the truth source (re-read what it shows)
    /// rather than conclude that nothing did. Saying this out loud is the whole reason truncation records
    /// a watermark: an empty answer would look exactly like "no changes" and freeze a stale screen.
    Gap,
}

/// The change feed after a cursor, **within one window**. `limit` bounds one read, so a reader that has
/// been away drains the feed in pages instead of materialising it; it returns [`FeedSlice::Gap`] when
/// truncation has passed the cursor, and a reader with no cursor yet (`after_id = 0`) is in the same
/// position by definition once anything has been trimmed, and is told so.
///
/// `window` is the project a closed reader may see — its rows and no others, by the `project` the drain
/// stamped on each one. `None` is the open reach (a human, the GUI), which narrows nothing and reads the
/// device's whole feed. A window is told [`FeedSlice::Gap`] for a second reason as well: a cursor from
/// before this store began stamping windows names rows nobody can attribute now, and dropping them
/// silently would look exactly like "nothing changed".
///
/// **A cursor the ledger has never reached is a gap too.** The valid range is the floor up to the head,
/// and a cursor above the head names a position in some other store's ledger — a copy carried to another
/// device, or this one wound back by a `restore`. Read as an empty page it would swallow every change
/// until the feed climbed past it, silently and for as long as that took; said out loud it costs one
/// reconcile. It is asked only when the page came back empty, so a reader with something to collect pays
/// nothing for it.
pub fn changes_since(
    conn: &Connection,
    after_id: i64,
    limit: i64,
    window: Option<i64>,
) -> Result<FeedSlice> {
    if after_id < feed_floor(conn, window)? {
        return Ok(FeedSlice::Gap);
    }
    // One row past the page, so "is there more?" costs no second query.
    let mut sel = Select::new();
    let (id, dataset, row_id, op) = (sel.col(FEED.id), sel.col(FEED.dataset), sel.col(FEED.row_id), sel.col(FEED.op));
    let mut after = Pred::cmp(FEED.id, ">", after_id);
    if let Some(project) = window {
        after = after.and(Pred::eq(FEED.project, project));
    }
    let mut page = Sql::from(&sel, FEED.table);
    page.push_where(Some(&after))
        .order_by([Sort::by(FEED.id)])
        .limit(limit.saturating_add(1));
    let mut stmt = conn.prepare(page.text()).map_err(StoreEngineError::from)?;
    let mut rows = stmt
        .query_map(rusqlite::params_from_iter(page.params()), |r| {
            Ok(FeedRow { id: id.get(r)?, dataset: dataset.get(r)?, row_id: row_id.get(r)?, op: op.get(r)? })
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreEngineError::from)?;
    if rows.is_empty() && after_id > change_feed_head(conn)? {
        return Ok(FeedSlice::Gap);
    }
    let more = rows.len() as i64 > limit;
    rows.truncate(limit.max(0) as usize);
    Ok(FeedSlice::Changes { rows, more })
}

/// **The feed's floor for one reader**: the id below which the feed can no longer say what changed for
/// it. A cursor under this has lost changes it never saw, which is what [`changes_since`] answers
/// [`FeedSlice::Gap`] to — and what a cursor being handed *out* has to stay clear of
/// ([`crate::sync_snapshot`]). Both ask this one question, so the position a snapshot names and the
/// position a read accepts cannot drift apart.
///
/// Every reader has the truncation floor, cut by
/// [`super::engine::StoreEngine::trim_change_feed_if_due`]. A **window** has a second: the stretch
/// written before this store began stamping each change with the window it belongs to
/// ([`super::engine::META_FEED_WINDOWS_FROM`]) names rows nobody can attribute now, so a window reading
/// across it would be handed a page with holes in it. The open reach has no such floor — those rows are
/// its rows either way.
pub fn feed_floor(conn: &Connection, window: Option<i64>) -> Result<i64> {
    let truncated = meta_i64(conn, super::engine::META_FEED_TRUNCATED_THROUGH)?;
    match window {
        None => Ok(truncated),
        Some(_) => Ok(truncated.max(meta_i64(conn, super::engine::META_FEED_WINDOWS_FROM)?)),
    }
}

/// One of the store's scalar watermarks, as the integer it was written as. The scalars are text
/// (`store_meta` is one key/value table for all of them), and a key nobody has written carries no row at
/// all — which reads back as `0`, said by the absence rather than by a `COALESCE`.
fn meta_i64(conn: &Connection, key: &str) -> Result<i64> {
    let mut sel = Select::new();
    let mark = sel.expr::<i64>(format!("CAST({} AS INTEGER)", META.value.to_sql()));
    let mut sql = Sql::from(&sel, META.table);
    sql.push_where(Some(&Pred::eq(META.key, key)));
    conn.query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| mark.get(r))
        .optional()
        .map(|v| v.unwrap_or(0))
        .map_err(StoreEngineError::from)
}

/// The feed's newest id — the cursor a reader starts from when it has just loaded the store from the
/// truth source and only wants what happens *next*. `0` on an empty feed.
pub fn change_feed_head(conn: &Connection) -> Result<i64> {
    let mut sel = Select::new();
    // An aggregate over no rows is `NULL`, and an empty feed's head is `0` — the registry types the
    // column, not what `MAX` does to it.
    let head = sel.expr::<i64>(format!("COALESCE(MAX({}), 0)", FEED.id.to_sql()));
    let sql = Sql::from(&sel, FEED.table);
    conn.query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| head.get(r))
        .map_err(StoreEngineError::from)
}

/// The columns of the per-project sync version.
const PV: col::project_version::Cols = col::project_version::ALL;

/// One project's **sync version** — the feed id the last transaction that touched it reached, stamped by
/// [`super::write::WriteTx::commit`]. `0` for a project nothing has written since the stamping began, and
/// for one that is not there: an id with no row answers the same as a project with no writes, because
/// what the number is for is deciding whether to re-send, and both say "you have nothing of mine yet".
pub fn project_version(conn: &Connection, project_id: i64) -> Result<i64> {
    let mut sel = Select::new();
    let version = sel.col(PV.version);
    let mut sql = Sql::from(&sel, PV.table);
    sql.push_where(Some(&Pred::eq(PV.project_id, project_id)));
    conn.query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| version.get(r))
        .optional()
        .map(|v| v.unwrap_or(0))
        .map_err(StoreEngineError::from)
}

/// Whether any live `blob` attachment still points at these bytes — the single-hash question the delete
/// path asks instead of materialising the whole root set. Content-addressing means two attachments can
/// share one blob, so "the attachment that held it is gone" is *not* "the bytes are garbage": only this
/// answers that.
pub fn is_blob_referenced(conn: &Connection, hash: &str) -> Result<bool> {
    exists_row(conn, ATT.id, &holds_blob(hash))
}

/// The attachment's columns, unaliased — the table names itself.
const ATT: col::attachment::Cols = col::attachment::ALL;

/// An attachment in `blob` mode holding exactly these bytes. `kind` is what makes the read ignore the
/// `url`-mode rows, whose `blob_hash` is `NULL` and could never match anyway — saying it keeps the
/// question ("is this blob referenced") the same one the refcount answers.
fn holds_blob(hash: &str) -> Pred {
    Pred::eq(ATT.kind, "blob").and(Pred::eq(ATT.blob_hash, hash))
}

/// Blob-mode attachments that carry a hash at all — the set both hash readers project.
fn any_blob() -> Pred {
    Pred::eq(ATT.kind, "blob").and(Pred::is_not_null(ATT.blob_hash))
}

/// Distinct blob hashes over the attachments the predicate selects. The column is nullable in the
/// registry (a `url`-mode row carries none), so it reads back as an `Option` and the `None`s fall out
/// here rather than being claimed away in the projection.
fn blob_hashes<C: FromIterator<String>>(conn: &Connection, pred: &Pred) -> Result<C> {
    let mut sel = Select::new();
    sel.distinct();
    let hash = sel.col(ATT.blob_hash);
    let mut sql = Sql::from(&sel, ATT.table);
    sql.push_where(Some(pred));
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| hash.get(r))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<Option<String>>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows.into_iter().flatten().collect())
}

/// The blob hashes of the attachments hanging off one polymorphic target — read *before* the rows go, so
/// a delete can hand its caller the exact set of blobs it may have orphaned.
pub fn blob_hashes_for_target(
    conn: &Connection,
    target_type: AttachmentTarget,
    target_id: i64,
) -> Result<Vec<String>> {
    blob_hashes(conn, &any_blob().and(on_target(target_type, target_id)))
}

/// Every blob hash the store's attachments reference. It is most of the GC root set but not all of it —
/// the images a human registered name their originals too ([`crate::Store::gc_blobs`] adds those).
pub fn referenced_blob_hashes(conn: &Connection) -> Result<std::collections::HashSet<String>> {
    blob_hashes(conn, &any_blob())
}

/// Every blob hash a project's icon names as its original (`AMB-D-839`) — the other half of the GC root
/// set that lives in the engine. A project with no icon carries NULL, so the `None`s fall out here.
pub fn project_icon_sources(conn: &Connection) -> Result<std::collections::HashSet<String>> {
    const P: col::project::Cols = col::project::ALL;
    let mut sel = Select::new();
    sel.distinct();
    let source = sel.col(P.icon_source);
    let mut sql = Sql::from(&sel, P.table);
    sql.push_where(Some(&Pred::is_not_null(P.icon_source)));
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| source.get(r))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<Option<String>>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows.into_iter().flatten().collect())
}

/// How many live `blob` attachments reference `hash` — its refcount. Zero means the bytes are
/// collectible. Counts the stored metadata rows, independent of whether the bytes are present locally.
pub fn blob_refcount(conn: &Connection, hash: &str) -> Result<i64> {
    let mut sel = Select::new();
    let count = sel.count_all();
    let mut sql = Sql::from(&sel, ATT.table);
    sql.push_where(Some(&holds_blob(hash)));
    conn.query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| count.get(r))
        .map_err(StoreEngineError::from)
}

/// The attachments of one polymorphic target. The target is a `(type, id)` pair rather than a foreign
/// key — no `REFERENCES` can branch on a sibling column — so the two halves are asked for together, and
/// an id is never matched without the type that says what it names. The type stays
/// [`AttachmentTarget`] up to here and falls to text only for the
/// parameter: what the `CHECK` on that column accepts is then what the caller is able to say.
fn on_target(target_type: AttachmentTarget, target_id: i64) -> Pred {
    Pred::eq(ATT.target_type, target_type.as_str()).and(Pred::eq(ATT.target_id, target_id))
}

/// One live attachment's metadata, as the store holds it. The blob bytes are
/// out-of-band, so this is purely the metadata the GUI viewer needs to dispatch on `mime` and to
/// build a stream URL (`blob_hash`); `url`-mode rows carry `url` instead. `created_by_kind` is the
/// stored facet text (`human`/`ai`) or `None` when there is none.
#[derive(Debug, Clone)]
pub struct AttachmentRow {
    pub id: i64,
    pub kind: String,
    pub blob_hash: Option<String>,
    pub filename: Option<String>,
    pub mime: Option<String>,
    pub size_bytes: Option<i64>,
    pub url: Option<String>,
    pub created_by_kind: Option<String>,
}

/// Live attachments on one target (task/decision), in attach order — the read-model query behind the
/// GUI viewer. Mirrors the CLI `attach ls` set (live only, ordered by `order_key`), read off the indexed
/// read-model so the GUI read path stays O(result).
pub fn attachments_for_target(
    conn: &Connection,
    target_type: AttachmentTarget,
    target_id: i64,
) -> Result<Vec<AttachmentRow>> {
    let mut sel = Select::new();
    let (id, kind, blob_hash, filename) =
        (sel.col(ATT.id), sel.col(ATT.kind), sel.col(ATT.blob_hash), sel.col(ATT.filename));
    let (mime, size_bytes, url, created_by_kind) =
        (sel.col(ATT.mime), sel.col(ATT.size_bytes), sel.col(ATT.url), sel.col(ATT.created_by_kind));
    let mut sql = Sql::from(&sel, ATT.table);
    sql.push_where(Some(&on_target(target_type, target_id)))
        .order_by([Sort::by(ATT.order_key), Sort::by(ATT.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok(AttachmentRow {
                id: id.get(r)?,
                kind: kind.get(r)?,
                blob_hash: blob_hash.get(r)?,
                filename: filename.get(r)?,
                mime: mime.get(r)?,
                size_bytes: size_bytes.get(r)?,
                url: url.get(r)?,
                created_by_kind: created_by_kind.get(r)?,
            })
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// Every live task id in the read-model (one indexed pass over `task`). The GUI's device-state GC
/// (`gc_device_state`) unions this across stores to know which read-receipt / inbox-archive ids are
/// still real; it needs the full live set, not a page.
pub fn live_task_ids(conn: &Connection) -> Result<Vec<i64>> {
    select_ids(conn, col::task::ALL.id, None)
}

/// Resolve a task's current title from the read-model, or `None` when no live task carries that id
/// (a non-task row, or a deleted/absent task). Used to label rows that are keyed by a raw id
/// (e.g. a task id) without the caller touching SQL.
pub fn task_title(conn: &Connection, id: i64) -> Result<Option<String>> {
    const TA: col::task::Cols = col::task::ALL;
    scalar_by_id(conn, TA.id, TA.title, id)
}

/// [`task_title`] of every one of `ids` at once, by id. A task that is gone is not among them.
pub fn task_titles(conn: &Connection, ids: impl IntoIterator<Item = i64>) -> Result<HashMap<i64, String>> {
    const TA: col::task::Cols = col::task::ALL;
    scalars_by_ids(conn, TA.id, TA.title, ids)
}

/// Live task ids carrying friendly `number` (the `AMB-T-n` / `#n` / `T-n` resolve). Numbers are device-global, so
/// this is context-free — one number names at most one live task. Mirrors the predicate of
/// [`crate::ops::task`]'s `resolve_number`.
pub fn task_ids_by_number(conn: &Connection, number: u32) -> Result<Vec<i64>> {
    const TA: col::task::Cols = col::task::ALL;
    select_ids(conn, TA.id, Some(&Pred::eq(TA.id, i64::from(number))))
}

/// The task-comment id `reference` names, or none. A comment carries no conversational number, so its
/// key **is** its whole handle — the reference is the decimal key, exactly. Returns a `Vec` (0 or 1) so
/// the caller collapses it with the same `pick_id` every other resolver uses.
pub fn resolve_task_comment(conn: &Connection, reference: &str) -> Result<Vec<i64>> {
    resolve_by_key(conn, crate::idref::RefKind::TaskComment, col::task_comment::ALL.id, reference)
}

/// The attachment id `reference` names — behind the CLI's `attach show` / `open` / `rm`, which address
/// an attachment by its key. A removed attachment is not addressable: its row is gone.
pub fn resolve_attachment(conn: &Connection, reference: &str) -> Result<Vec<i64>> {
    resolve_by_key(conn, crate::idref::RefKind::Attachment, col::attachment::ALL.id, reference)
}

/// The live decision-comment id `reference` names — the decision counterpart of
/// [`resolve_task_comment`]. The two comment tables number independently, so a caller may query both
/// and treat any hit as unambiguous within its own table.
pub fn resolve_decision_comment(conn: &Connection, reference: &str) -> Result<Vec<i64>> {
    resolve_by_key(conn, crate::idref::RefKind::DecisionComment, col::decision_comment::ALL.id, reference)
}

/// Resolve a reference that is nothing but a key, against the table `id` belongs to. A reference that
/// is not a decimal key (empty, blank, a word) matches nothing — it must fail to resolve, never
/// silently hit the only row.
fn resolve_by_key(
    conn: &Connection,
    kind: crate::idref::RefKind,
    id: Col<Int, NotNull>,
    reference: &str,
) -> Result<Vec<i64>> {
    let Some(n) = crate::ops::parse_id_ref(kind, reference) else {
        return Ok(Vec::new());
    };
    select_ids(conn, id, Some(&Pred::eq(id, n)))
}


/// Live decision ids carrying friendly `number` (the `AMB-D-n` / `D-n` / `#n` resolve). Decisions number in their
/// own device-global space, so this scans only `decision` and needs no project context. Mirrors
/// [`crate::ops::decision`]'s `resolve_number`.
pub fn decision_ids_by_number(conn: &Connection, number: u32) -> Result<Vec<i64>> {
    const D: col::decision::Cols = col::decision::ALL;
    select_ids(conn, D.id, Some(&Pred::eq(D.id, i64::from(number))))
}

/// Live project ids resolved by **key OR exact name**. Collapsed by `pick_id`; `id`/`name` overlap
/// cannot double-count since `SELECT id` runs over distinct rows. The name arm is why
/// `--project '<full name>'` resolves, not just the key.
pub fn resolve_project(conn: &Connection, reference: &str) -> Result<Vec<i64>> {
    const P: col::project::Cols = col::project::ALL;
    select_ids(conn, P.id, Some(&key_or_name_pred(crate::idref::RefKind::Project, P.id, P.name, reference)))
}

/// The greatest id ever **issued** for `tables` — not the greatest currently present. The distinction
/// matters because deletes are physical: `MAX(id)` alone would hand the number of a deleted row straight
/// to the next record, and a conversational number is a **name** that must keep meaning the record it was
/// written for. So the record tables are `INTEGER PRIMARY KEY AUTOINCREMENT` (see [`super::schema`]) and
/// SQLite keeps the high-water mark in `sqlite_sequence`, which a delete does not lower. `MAX(id)` is
/// still taken alongside it: a store whose tables carry no `AUTOINCREMENT` (or an engine opened unchecked
/// in a test) has no sequence row, and the live maximum is the best it can offer. Raw by necessity: the
/// tables come in **as names**, and the two tables read here — `sqlite_master`, `sqlite_sequence` — are
/// SQLite's own bookkeeping, which the registry does not declare and `col::` therefore cannot name.
fn high_water(conn: &Connection, tables: &[&str]) -> Result<i64> {
    let has_seq: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'sqlite_sequence')",
            [],
            |r| r.get(0),
        )
        .map_err(StoreEngineError::from)?;
    let mut mark = 0i64;
    for table in tables {
        let present: i64 = conn
            .query_row(&format!("SELECT COALESCE(MAX(id), 0) FROM \"{table}\""), [], |r| r.get(0))
            .map_err(StoreEngineError::from)?;
        mark = mark.max(present);
        if has_seq {
            let issued: i64 = conn
                .query_row(
                    "SELECT COALESCE((SELECT seq FROM sqlite_sequence WHERE name = ?1), 0)",
                    [table],
                    |r| r.get(0),
                )
                .map_err(StoreEngineError::from)?;
            mark = mark.max(issued);
        }
    }
    Ok(mark)
}

/// The next id of the **activity sequence** — one counter shared by the file ledger's system events and
/// the `task_comment` table. Those two streams pull from one sequence so that `id` alone separates them:
/// with a counter each, both would hold an id `1`, and the timeline's key would tie within one second.
/// The numbers are sparse in the table (an event consumes one the next comment will not take), which costs
/// nothing because these ids are internal, unlike `task.id`/`decision.id` (the conversational numbers).
/// Only one of the two streams leaves a row behind — a system event lives in the file alone, so there is no
/// `MAX(id)` for the next call to see, and two events in a row would be handed the same id; every event
/// therefore parks its id in [`ACTIVITY_HIGH_WATER`], inside the transaction that caused it, and this is
/// where the two marks meet.
///
/// It is **not** the timeline's whole key. `decision_comment` is a third source on that timeline and
/// numbers its rows against its own table, so the key carries which sequence a row came from
/// ([`crate::activity::Seq`]) — this counter is what makes the tie-break work *within* the pair above,
/// not across every source. A new source is free to number itself, as long as the key can name it.
pub fn next_activity_id(conn: &Connection) -> Result<i64> {
    let rows = high_water(conn, &["task_comment"])?;
    Ok(rows.max(activity_high_water(conn)?) + 1)
}

/// `PRAGMA data_version` — SQLite's own answer to *"has another connection committed?"*. The number
/// itself means nothing; only a **change of it, read from the same connection, means something**: it moves
/// when any *other* connection commits, and never for this connection's own writes. That is exactly the
/// question a watcher asks, and the one a file's timestamps only guess at — in WAL mode an external
/// writer's commit lands in `store.sqlite-wal` and leaves the main file's mtime untouched. Two
/// consequences the caller has to hold on to: keep the connection, because values from two different
/// connections are not comparable (SQLite says so), so a poller that opens a fresh connection each round
/// learns nothing; and a file swapped out from under it is a separate question — a rewrite that replaces
/// the file (`fold`, `restore`, a migration) leaves the old connection reading the old inode, where
/// nothing will ever commit again, so the caller watches the file's identity for that and reopens rather
/// than expecting this to report it.
pub fn data_version(conn: &Connection) -> Result<i64> {
    conn.query_row("PRAGMA data_version", [], |r| r.get(0)).map_err(StoreEngineError::from)
}

/// `store_meta` key holding the highest activity id handed to a **row-less** event (a system event, which
/// lives only in the file ledger), so the sequence keeps climbing across events the DB does not remember.
pub const ACTIVITY_HIGH_WATER: &str = "activity_high_water";

/// The mark [`ACTIVITY_HIGH_WATER`] carries — 0 when no row-less event was ever recorded, and 0 again if
/// the scalar is somehow unreadable: a lost mark can only mean re-using an id the ledger already passed,
/// never skipping one, so the sequence degrades the same way the ledger does.
fn activity_high_water(conn: &Connection) -> Result<i64> {
    Ok(crate::store_engine::engine::read_meta(conn, ACTIVITY_HIGH_WATER)
        .map_err(StoreEngineError::from)?
        .and_then(|v| v.parse().ok())
        .unwrap_or(0))
}

/// The next dense INTEGER `id` for `table` — one above the highest ever issued ([`high_water`]), or 1 on
/// an empty table (rowids start at 1). The ops layer central-allocates it here: this is the read half of
/// a create's read-then-write, taken under the write lock the create's `BEGIN IMMEDIATE` already holds,
/// so two concurrent writers cannot mint the same id. For `task` / `decision` this id **is** the
/// conversational number; for every other record table it is an internal dense key. `table` is a
/// `'static` registry literal at each call site, never user input, so the interpolation is not an
/// injection vector.
pub fn next_id(conn: &Connection, table: &str) -> Result<i64> {
    Ok(high_water(conn, &[table])? + 1)
}

/// The greatest `order_key` among the live attachments of one target, or `None` when it has none. A new
/// attachment goes after it, so the read must sit inside the write's transaction — two concurrent
/// attachments to the same target would otherwise read the same maximum and take the same key.
pub fn max_attachment_order_key(
    conn: &Connection,
    target_type: AttachmentTarget,
    target_id: i64,
) -> Result<Option<String>> {
    const A: col::attachment::Cols = col::attachment::ALL;
    let mut sel = Select::new();
    // MAX over a column: an aggregate, so the registry cannot type it — an empty target has no row to
    // take the maximum of, and the aggregate answers NULL rather than nothing.
    let max = sel.expr::<Option<String>>(format!("MAX({})", A.order_key.name()));
    let pred = Pred::eq(A.target_type, target_type.as_str()).and(Pred::eq(A.target_id, target_id));
    let mut sql = Sql::from(&sel, A.table);
    sql.push_where(Some(&pred));
    conn.query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| max.get(r))
        .map_err(StoreEngineError::from)
}

/// The placement siblings `(task_id, order_key)` for a task home in `project_id`, restricted to live
/// tasks, ordered by `order_key` ASC (BINARY collation agrees with Rust's byte-wise `String` ordering
/// that [`crate::ops::place`] assumes), then by `id` ASC — the same last key the task list sorts by, so
/// that siblings whose keys collide (a store fault, never a tie to rely on) read in the order they are
/// shown. `exclude_task` drops one task id (the one being moved); the caller feeds the result to
/// `ops::place` unchanged.
pub fn placement_siblings(
    conn: &Connection,
    project_id: i64,
    exclude_task: Option<i64>,
) -> Result<Vec<(i64, String)>> {
    // Placement is task-held: read the task's own project/order_key.
    let mut sel = Select::new();
    let (id, order_key) = (sel.col(T.id), sel.col(T.order_key));
    let pred = Pred::is_not_null(T.order_key).and(Pred::eq(T.project_id, project_id));
    let mut sql = Sql::from(&sel, T.table);
    sql.push_where(Some(&pred)).order_by([Sort::by(T.order_key), Sort::by(T.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            // `order_key` is nullable in the registry, and the predicate above is what makes it present.
            Ok((id.get(r)?, order_key.get(r)?.unwrap_or_default()))
        })
        .map_err(StoreEngineError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (tid, order_key) = row.map_err(StoreEngineError::from)?;
        if exclude_task == Some(tid) {
            continue;
        }
        out.push((tid, order_key));
    }
    Ok(out)
}


/// The task's current `status`, or `None` when there is no such row — the read half of the
/// reserve guard's compare-and-swap: `todo → in_progress` may only succeed from `todo`, and the
/// transition it guards against is *another process* having reserved the task. Only the truth source can
/// answer that, so the write path reads the status here, inside its own `BEGIN IMMEDIATE` transaction,
/// where no second writer can slip between the read and the UPDATE. An unparseable status is treated as
/// `None`: a row the reserve guard cannot reason about must not be reservable.
pub fn task_status(conn: &Connection, id: i64) -> Result<Option<crate::model::TaskStatus>> {
    const TA: col::task::Cols = col::task::ALL;
    Ok(scalar_by_id(conn, TA.id, TA.status, id)?
        .as_deref()
        .and_then(crate::model::TaskStatus::parse))
}

/// [`task_status`] of every one of `ids` at once, by id. One it answers `None` for is not among them.
pub fn task_statuses(
    conn: &Connection,
    ids: impl IntoIterator<Item = i64>,
) -> Result<HashMap<i64, crate::model::TaskStatus>> {
    const TA: col::task::Cols = col::task::ALL;
    Ok(scalars_by_ids(conn, TA.id, TA.status, ids)?
        .into_iter()
        .filter_map(|(id, status)| Some((id, crate::model::TaskStatus::parse(&status)?)))
        .collect())
}

/// Whether this task's creation is still open, read for the same reason [`task_status`] is: the guard on a
/// status transition judges on it (`AMB-D-846`), and only the truth source, read inside the write
/// transaction, can say whether another device finished the creation a moment ago. A row that is not there
/// answers `false` — the status guard ahead of it is what turns a missing task into `not_found`, and this
/// read has nothing to add to that.
pub fn task_draft(conn: &Connection, id: i64) -> Result<bool> {
    const TA: col::task::Cols = col::task::ALL;
    Ok(scalar_by_id(conn, TA.id, TA.draft, id)?.unwrap_or(false))
}

/// The project this task is filed under, or `None` when it is unfiled (inbox) or gone. Read inside the
/// system event's transaction, because the activity ledger's line carries the project itself — the file
/// cannot join against the DB.
pub fn task_project_id(conn: &Connection, id: i64) -> Result<Option<i64>> {
    const TA: col::task::Cols = col::task::ALL;
    Ok(scalar_by_id(conn, TA.id, TA.project_id, id)?.flatten())
}

/// What holds `ready` down for this task ([`crate::view::ReserveBlocker`]), read inside the reserving
/// transaction so the guard sees the truth source rather than the caller's snapshot (the same reason the
/// CAS reads [`task_status`] here). Open blockers first, then unsettled premises, each in edge-`id`
/// order, then a start that has not arrived; the premise query resolves the superseding decision in
/// the same pass, so the error can name the relink target. The three arms are the three premises of
/// [`crate::view::is_ready`], so the guard refuses exactly what the reads call not ready — `today` and
/// `now` are the caller's reference day and instant, for the same reason the reads take them.
pub fn reserve_blockers(
    conn: &Connection,
    task_id: i64,
    today: NaiveDate,
    now: crate::time::Timestamp,
) -> Result<Vec<crate::view::ReserveBlocker>> {
    use crate::view::ReserveBlocker;

    let mut out = Vec::new();
    {
        const B: col::task::Cols = col::task::of("b");
        const DEP: col::task_dependency::Cols = col::task_dependency::of("d");
        // `id` **is** the conversational number, and it is never null.
        let mut sel = Select::new();
        let number = sel.col(B.id);
        let pred = Pred::eq(DEP.task_id, task_id).and(still_open(B.status));
        let mut sql = Sql::from(&sel, DEP.table);
        sql.join(B.table, same(B.id, DEP.blocked_by_id))
            .push_where(Some(&pred))
            .order_by([Sort::by(DEP.id)]);
        let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(sql.params()), |r| {
                Ok(ReserveBlocker::OpenBlocker { label: crate::idref::task(number.get(r)?) })
            })
            .map_err(StoreEngineError::from)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreEngineError::from)?;
        out.extend(rows);
    }
    {
        // An `id` **is** the conversational number (`D-<id>`); the premise's is never null, the
        // successor's is (the `LEFT JOIN` finds no row when nothing supersedes it) — which is why the
        // successor is named as an expression rather than the column, whose registry type says NOT NULL.
        const L: col::decision_task_link::Cols = col::decision_task_link::of("l");
        const DC: col::decision::Cols = col::decision::of("dc");
        const SUCC: col::decision::Cols = col::decision::of("succ");
        let mut sel = Select::new();
        let (number, status) = (sel.col(DC.id), sel.col(DC.status));
        // The successor is reached through a `LEFT JOIN`, so its `NOT NULL` id comes back NULL when
        // nothing supersedes the premise — the optionality is the join's, which the registry cannot say
        // (see `Col::nullable`).
        let successor_number = sel.col(SUCC.id.nullable());

        // Which premises block is `unsettled_premise`, shared with the `ready:` filter and the card
        // reads; who supersedes one is `first_superseder`, shared with `premise_successor` — so the
        // guard cannot come to disagree with the reads about either half.
        let mut sql = Sql::from(&sel, L.table);
        sql.join(DC.table, same(DC.id, L.decision_id))
            // The successor is the scalar subquery's answer, not a column of a table this query names —
            // the only `ON` here that is not a column-to-column `same`.
            .left_join(
                SUCC.table,
                Pred::plain(format!("{} = {}", SUCC.id.to_sql(), first_superseder(DC.id))),
            )
            .push_where(Some(&Pred::eq(L.task_id, task_id).and(unsettled_premise(DC))))
            .order_by([Sort::by(L.id)]);

        let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(sql.params()), |r| {
                Ok((number.get(r)?, status.get(r)?, successor_number.get(r)?))
            })
            .map_err(StoreEngineError::from)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreEngineError::from)?;
        for (number, status, successor_number) in rows {
            let Some(status) = crate::model::DecisionStatus::parse(&status) else { continue };
            out.push(ReserveBlocker::UnsettledPremise {
                label: crate::idref::decision(number),
                status,
                superseded_by: successor_number.map(crate::idref::decision),
            });
        }
    }
    {
        // The last two premises, both read off the row this guard is about, from the same transaction as
        // the two above — a start the caller edited a moment ago, or a creation they finished a
        // moment ago, is already in view.
        const TA: col::task::Cols = col::task::ALL;
        let on = scalar_by_id(conn, TA.id, TA.start_on, task_id)?.flatten();
        let at = scalar_by_id(conn, TA.id, TA.start_at, task_id)?.flatten();
        // A start that will not parse is raised, not shrugged off: letting a reservation through on an
        // unreadable declaration is the one answer that cannot be right.
        let start = parse_card_schedule(on, at).map_err(StoreEngineError::from)?;
        if let Some(start) = crate::view::not_started_until(start, today, now) {
            out.push(ReserveBlocker::NotStartedYet { start });
        }
        // The values a person has yet to close, before the draft for the reason the draft is last.
        for waiting in waiting_on_values(conn, [task_id])?.remove(&task_id).unwrap_or_default() {
            out.push(ReserveBlocker::WaitingOnValue { axis: waiting.axis, value: waiting.value });
        }
        // Last, because it is the reason a reader acts on last: the others name work elsewhere, and
        // this one is settled on the task in front of them (`AMB-D-553`).
        if scalar_by_id(conn, TA.id, TA.draft, task_id)?.unwrap_or(false) {
            out.push(ReserveBlocker::StillDraft);
        }
    }
    Ok(out)
}

/// EXISTS a task with this id (a row exists ⇒ it is live) — the liveness guard the write path runs
/// before a move ([`crate::ops::task::move_to`]).
pub fn task_live(conn: &Connection, id: i64) -> Result<bool> {
    const TA: col::task::Cols = col::task::ALL;
    exists_row(conn, TA.id, &Pred::eq(TA.id, id))
}

/// EXISTS an open task carrying a due day — the whole device, whatever project it sits in.
///
/// What the tick's banner asks before it offers to start warning about days (`AMB-D-718`): a store whose
/// every dated task is over has nothing for the warning to say, and offering to switch it on there is a
/// question that buys the person nothing.
///
/// Open is closed-or-not (`AMB-D-397`), so `done` and `rejected` both drop out — the same cut the warning
/// itself takes (`crate::due`). No reach: this is a device question, asked by the app about the machine it
/// is running on, and a project-shaped answer would offer the timer to one board and not the next.
///
/// Kept off a table scan by the partial index over `due_on` (`schema::EXTRA_SQL`): the banner is judged on
/// every launch, and a store where nobody uses due days is exactly the one where an unindexed EXISTS has
/// to read every task to say no.
pub fn any_open_task_is_dated(conn: &Connection) -> Result<bool> {
    const TA: col::task::Cols = col::task::ALL;
    exists_row(conn, TA.id, &Pred::is_not_null(TA.due_on).and(still_open(TA.status)))
}

/// The project a task belongs to — the one column a reach check needs ([`crate::reach::Reach`]).
/// The outer `None` is no such row; `Some(None)` is a task in no project. The two are kept apart so a
/// missing id is answered `not_found` rather than `out_of_reach` (`AMB-D-986`). O(1) on the primary key.
pub fn task_project(conn: &Connection, id: i64) -> Result<Option<Option<i64>>> {
    const TA: col::task::Cols = col::task::ALL;
    scalar_by_id(conn, TA.id, TA.project_id, id)
}

/// The project a decision belongs to — the decision twin of [`task_project`].
pub fn decision_project(conn: &Connection, id: i64) -> Result<Option<i64>> {
    const D: col::decision::Cols = col::decision::ALL;
    // A decision's project is NOT NULL in the registry, so the only `None` here is "no such row".
    scalar_by_id(conn, D.id, D.project_id, id)
}

/// Live `(id, order_key)` rows from `table`, optionally scoped by a `(column, value)` owner filter,
/// dropping `exclude`, ascending by `order_key` (BINARY collation agrees with Rust's byte-wise `String`
/// ordering, which [`crate::ops::place`] assumes when it computes a between-key). Shared by the project
/// / dimension / dimension value sibling twins.
fn order_siblings(
    conn: &Connection,
    id: Col<Int, NotNull>,
    order_key: Col<SqlText, NotNull>,
    scope: Option<Pred>,
    exclude: Option<i64>,
) -> Result<Vec<(i64, String)>> {
    let mut sel = Select::new();
    let (id_slot, key_slot) = (sel.col(id), sel.col(order_key));
    let mut sql = Sql::from(&sel, id.table());
    sql.push_where(scope.as_ref()).order_by([Sort::by(order_key)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok((id_slot.get(r)?, key_slot.get(r)?))
        })
        .map_err(StoreEngineError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, order_key) = row.map_err(StoreEngineError::from)?;
        if exclude == Some(id) {
            continue;
        }
        out.push((id, order_key));
    }
    Ok(out)
}

/// Live project placement siblings, in `order_key` order.
pub fn project_siblings(conn: &Connection, exclude: Option<i64>) -> Result<Vec<(i64, String)>> {
    const P: col::project::Cols = col::project::ALL;
    order_siblings(conn, P.id, P.order_key, None, exclude)
}

/// Live dimension siblings within one project. Read inside the operation's transaction, because
/// `order_key` placement is a read-then-write: two writers that scan the same siblings both land on the
/// same key.
pub fn dimension_siblings(
    conn: &Connection,
    project_id: i64,
    exclude: Option<i64>,
) -> Result<Vec<(i64, String)>> {
    const D: col::dimension::Cols = col::dimension::ALL;
    order_siblings(conn, D.id, D.order_key, Some(Pred::eq(D.project_id, project_id)), exclude)
}

/// The project's required axes for one side (`AMB-D-734`, `AMB-D-925`), as `(id, name)` in display
/// order — the premise [`crate::ops::task::finish_creating`] reads at its door and
/// [`crate::ops::decision::finish_writing`] at its own. Read inside the writer's transaction: the flag is one
/// an `update` in another transaction can raise, and a creation finished against a stale answer is one
/// that got through a premise the store already held.
pub fn required_dimensions(
    conn: &Connection,
    project_id: i64,
    side: crate::model::ClassifiedSide,
) -> Result<Vec<(i64, String)>> {
    const D: col::dimension::Cols = col::dimension::ALL;
    let mut sel = Select::new();
    let (id, name) = (sel.col(D.id), sel.col(D.name));
    // `required` is one flag, and which side it bites on is the axis's own `applies_to` to say
    // (`AMB-D-789`): an axis that classifies only decisions must not hold a task's creation, and one
    // that classifies only tasks must not hold an acceptance.
    let pred = Pred::eq(D.project_id, project_id)
        .and(Pred::eq(D.required, true))
        .and(Pred::is_in(D.applies_to, side.accepted().iter().map(|a| a.as_str())));
    let mut sql = Sql::from(&sel, D.table);
    sql.push_where(Some(&pred)).order_by([Sort::by(D.order_key), Sort::by(D.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| Ok((id.get(r)?, name.get(r)?)))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<(i64, String)>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// Live value siblings within one dimension. Same read-then-write reason as [`dimension_siblings`].
pub fn dimension_value_siblings(
    conn: &Connection,
    dimension_id: i64,
    exclude: Option<i64>,
) -> Result<Vec<(i64, String)>> {
    const V: col::dimension_value::Cols = col::dimension_value::ALL;
    order_siblings(conn, V.id, V.order_key, Some(Pred::eq(V.dimension_id, dimension_id)), exclude)
}

/// Every project slug already in use. The read half of `ops::project`'s slug derivation, which is a
/// read-then-write: two writers that scan the same set both derive `amenbo-2`, and the
/// `project_by_slug` unique index would then fail the second commit. Read it inside the writer's
/// transaction.
pub fn taken_project_slugs(conn: &Connection) -> Result<std::collections::HashSet<String>> {
    const P: col::project::Cols = col::project::ALL;
    let mut sel = Select::new();
    let slug = sel.col(P.slug);
    // A slug that was never written reads as absent whether it is `NULL` or `''` — the store's one
    // reading of "not written" (`Pred::is_blank`), so what is *taken* is its negation.
    let mut sql = Sql::from(&sel, P.table);
    sql.push_where(Some(&!Pred::is_blank(P.slug)));
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| slug.get(r))
        .map_err(StoreEngineError::from)?;
    let mut out = std::collections::HashSet::new();
    for row in rows {
        // The predicate has already dropped the unwritten ones, so every row carries a slug.
        if let Some(slug) = row.map_err(StoreEngineError::from)? {
            out.insert(slug);
        }
    }
    Ok(out)
}

/// Whether a record with this id exists in `dataset`'s table — the SQL twin of
/// scanning a `Database` collection for the id. Used where a mutation validates its targets against the
/// truth source before touching anything (`Store::hard_erase`). An unknown dataset name is a code defect,
/// not a missing row, so it errors rather than answering `false`.
pub fn record_exists(conn: &Connection, dataset: &str, id: i64) -> Result<bool> {
    // Raw by necessity: the table is chosen at **runtime** from the dataset name, so there is no
    // `col::` constant to name it with — the registry lookup below is what makes it a known table at all.
    let ds = super::schema::dataset(dataset).ok_or(StoreEngineError::UnknownDataset(dataset.to_string()))?;
    conn.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM {} WHERE id = ?1)", ds.name),
        [id],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n != 0)
    .map_err(StoreEngineError::from)
}

/// One comment row for a task's `comment list`, read from the persistent `task_comment` read-model.
/// `created_at` is the stored `to_rfc3339_z` form; the query layer parses it back to a `Timestamp`.
pub struct CommentRow {
    pub id: i64,
    /// Author facet (`human` / `ai`; None when there is none) — the display name comes from `config`
    /// keyed by this facet at the presentation layer.
    pub author_kind: Option<String>,
    pub text: String,
    /// `created_at` as stored (`to_rfc3339_z` form, fixed width — a faithful `ORDER BY` key).
    pub created_at: String,
    /// When the body was rewritten in place, if it ever was — the "edited" mark. `None` on a comment
    /// nobody has touched since posting.
    pub edited_at: Option<String>,
}

/// Live comments for one task, **oldest first** (`created_at ASC, id ASC` — ids are handed out in
/// creation order, so the id tiebreak agrees with `created_at`). Served from the read-model
/// `task_comment` table.
pub fn comment_list(conn: &Connection, task_id: i64) -> Result<Vec<CommentRow>> {
    const C: col::task_comment::Cols = col::task_comment::of("c");
    let mut sel = Select::new();
    let (id, author_kind, text, created_at, edited_at) =
        (sel.col(C.id), sel.col(C.author_kind), sel.col(C.text), sel.col(C.created_at), sel.col(C.edited_at));
    let mut sql = Sql::from(&sel, C.table);
    sql.push_where(Some(&Pred::eq(C.task_id, task_id)))
        .order_by([Sort::by(C.created_at), Sort::by(C.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok(CommentRow {
                id: id.get(r)?,
                author_kind: author_kind.get(r)?,
                text: text.get(r)?,
                created_at: created_at.get(r)?,
                edited_at: edited_at.get(r)?,
            })
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<CommentRow>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// Resolve a decision's current title from the read-model, or `None` when no live decision carries
/// that id. The decision analogue of [`task_title`] — lets a caller label a decision-keyed row (e.g.
/// `decision_comment_list`) without touching SQL.
pub fn decision_title(conn: &Connection, id: i64) -> Result<Option<String>> {
    const D: col::decision::Cols = col::decision::ALL;
    scalar_by_id(conn, D.id, D.title, id)
}

/// [`decision_title`] of every one of `ids` at once, by id. A decision that is gone is not among them.
pub fn decision_titles(conn: &Connection, ids: impl IntoIterator<Item = i64>) -> Result<HashMap<i64, String>> {
    const D: col::decision::Cols = col::decision::ALL;
    scalars_by_ids(conn, D.id, D.title, ids)
}

/// The project this decision belongs to, or `None` when it is gone. The decision analogue of
/// [`task_project_id`], and read for the same reason: the ledger's line carries the project itself,
/// because the file cannot join against the DB. The `None` is the decision's absence, not an unfiled
/// decision: `decision.project_id` is `NOT NULL` in the registry, so there is no inbox here the way there
/// is for a task.
pub fn decision_project_id(conn: &Connection, id: i64) -> Result<Option<i64>> {
    const D: col::decision::Cols = col::decision::ALL;
    scalar_by_id(conn, D.id, D.project_id, id)
}

/// Live comments for one decision, **oldest first** (`created_at ASC, id ASC`), served from the
/// read-model `decision_comment` table (mirrors [`comment_list`] for tasks). Seeks the decision's own
/// comments via the `decision_comment_by_decision` index.
pub fn decision_comment_list(conn: &Connection, decision_id: i64) -> Result<Vec<CommentRow>> {
    const C: col::decision_comment::Cols = col::decision_comment::of("c");
    let mut sel = Select::new();
    let (id, author_kind, text, created_at, edited_at) =
        (sel.col(C.id), sel.col(C.author_kind), sel.col(C.text), sel.col(C.created_at), sel.col(C.edited_at));
    let mut sql = Sql::from(&sel, C.table);
    sql.push_where(Some(&Pred::eq(C.decision_id, decision_id)))
        .order_by([Sort::by(C.created_at), Sort::by(C.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok(CommentRow {
                id: id.get(r)?,
                author_kind: author_kind.get(r)?,
                text: text.get(r)?,
                created_at: created_at.get(r)?,
                edited_at: edited_at.get(r)?,
            })
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<CommentRow>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// The decisions every one of `terms` lands on — the whole of `decision list`'s word narrowing, read
/// **once** and folded into the in-memory match as a set membership, so the listing costs one extra
/// query rather than a per-decision scan. A term may land on any of the decision's faces: its title, its
/// body, the body of one of its live comments, a label it is filed under, or the name of something
/// attached to it or to one of those comments — the same reach the task side has, arm for arm
/// (`AMB-D-781`).
///
/// No terms is no constraint — an all-whitespace text asks nothing, so every decision comes back rather
/// than none. Ids come back in id order.
pub fn decisions_matching_text(conn: &Connection, terms: &[String]) -> Result<Vec<i64>> {
    let mut sel = Select::new();
    let id = sel.col(DEC.id);
    let mut sql = Sql::from(&sel, DEC.table);
    sql.push_where(Pred::all(terms.iter().map(|t| decision_text_term(search::Term::Inline(t)))).as_ref())
        .order_by([Sort::by(DEC.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let ids = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| id.get(r))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<i64>>>()
        .map_err(StoreEngineError::from)?;
    Ok(ids)
}

/// One hit of a word search as SQL hands it over: the face it landed on, whose face it is, when it is
/// dated, and the text it landed in — from which the query layer cuts the snippet
/// ([`search::snippet`]). One row is one place a word is written, so a record with the word in its title
/// and in two of its comments is three rows.
pub struct SearchHitRow {
    pub face: HitFace,
    /// Which side the owner is: [`search::DATASET_TASK`] or [`search::DATASET_DECISION`]. Every hit
    /// belongs to one of the two, including the faces that are not held on the record itself — a label
    /// is the task's by the placement, an attachment by what it hangs off.
    pub owner_kind: String,
    pub owner_id: i64,
    pub owner_title: String,
    /// The comment the words are in, or the one the attachment hangs off — the timeline entry the reader
    /// needs to open to find them. `None` for a hit on the record's own faces.
    pub comment_id: Option<i64>,
    /// The hit's **own** instant (`AMB-D-449`): a comment is dated by when it was posted, anything else by
    /// when the text it sits in was last written.
    pub at: String,
    /// The face's text **as it was written** — the fold is the index's copy, never what comes back here.
    pub text: String,
}

/// One page of hits: the total before paging, and the page itself.
pub struct SearchPage {
    pub total_matched: usize,
    pub hits: Vec<SearchHitRow>,
}

/// The row shape every arm of the hit query projects, held to by the compiler ([`Union`]).
type HitSlots =
    (Slot<i64>, Slot<String>, Slot<i64>, Slot<String>, Slot<Option<i64>>, Slot<String>, Slot<String>);

/// Project one arm's row — the seam that keeps fourteen arms saying the same thing in the same order.
///
/// The face travels as its rank ([`HitFace::tier`]) rather than as a name, because the rank is what the
/// compound query orders by and the mapping back is total. `text` arrives as an **expression** rather
/// than a column: one face is a `COALESCE` of two (an attachment carries a filename or a url, never
/// both), and the rest hand in their own registry column through [`Expr::to_sql`].
#[allow(clippy::too_many_arguments)]
fn hit_slots(
    sel: &mut Select,
    face: HitFace,
    owner_kind: &str,
    owner_id: Col<Int>,
    owner_title: Col<SqlText>,
    comment_id: Option<Col<Int>>,
    at: Col<SqlText>,
    text: String,
) -> HitSlots {
    let tier = sel.expr::<i64>(face.tier().to_string());
    // The kind is grammar here, not data: the two spellings are this module's own constants.
    let kind = sel.expr::<String>(format!("'{owner_kind}'"));
    let id = sel.col(owner_id);
    let title = sel.col(owner_title);
    let comment = match comment_id {
        Some(c) => sel.col(c.nullable()),
        None => sel.expr::<Option<i64>>("NULL"),
    };
    let at = sel.col(at);
    let text = sel.expr::<String>(text);
    (tier, kind, id, title, comment, at, text)
}

/// Does this record's own copy of `columns` carry any of the terms — the question that makes one arm's
/// row a hit. Any term, not every one: what has to carry them all is the **record**, by the same six ways
/// in the list filters match by ([`task_word_sets`] / [`decision_word_sets`]), and that is asked of the
/// hits the arms found ([`kept_hits`]).
///
/// Membership of a set, not an `EXISTS` correlated to the arm's row, for the reason the record-level
/// predicate is one too (`AMB-D-511`): the term lookup inside a correlated subquery is a lookup the
/// statement can be made to repeat once per candidate row.
///
/// The terms are the ones the statement looked up at its head ([`search::Term::AnyAtHead`]): one name for
/// all of them, so what an arm writes does not grow with the number of words.
fn face_hit(dataset: &str, id: Col<Int>, columns: &[&str]) -> Pred {
    let any_column = Pred::any(columns.iter().map(|c| Pred::eq(SD.field, *c)));
    let mut carriers = IdSet::of(SD.table, SD.owner_id)
        .filter(Pred::eq(SD.owner_kind, dataset))
        .filter(search::Term::AnyAtHead.pred(SD));
    if let Some(p) = any_column {
        carriers = carriers.filter(p);
    }
    Pred::is_in_any(id, [carriers])
}

/// The name one side's record-level word set goes under: the records of that side that carry **every**
/// term. Namespaced the way the term lookups are, and for the same reason: a `WITH` name shadows a real
/// table of that name, silently and for the whole statement.
fn words_cte(owner_kind: &str) -> String {
    format!("search_words_{owner_kind}")
}

/// The name of what the set above is counted from: `(id, doc)`, a record of that side and a row of the
/// copy carrying one of the terms that reaches it by one of the six ways in.
fn reach_cte(owner_kind: &str) -> String {
    format!("search_reach_{owner_kind}")
}

/// One side's record-level word set, put at the head under [`words_cte`] — made once instead of in each
/// place that asks.
///
/// **One set for every term, not one per term.** The six ways in ([`task_word_sets`] /
/// [`decision_word_sets`]) are walked once, for the rows of the copy that carry any of the terms, and read
/// as pairs of the record and the row that took the walk there. Each row's term is then read off the head
/// ([`search::TERMS_CTE`]), and a record is in the set when all `terms` of them reached it — the AND, over
/// the record, that a set per term ANDed together says. Written as a set per term, every place that asks
/// names one per word, and SQLite writes each name's body out again at every one of them: three words over
/// fourteen arms was past its ceiling. `MATERIALIZED` for the reason the term lookups carry it: left to
/// itself SQLite may inline a `WITH` name into every use, which is the repetition being taken out.
fn push_words_cte(
    head: &mut Sql,
    owner_kind: &str,
    terms: usize,
    sets: impl IntoIterator<Item = IdSet>,
) {
    let Some(union) = id_union(sets.into_iter().map(|set| set.paired_with(SD.id))) else { return };
    let (reach, words, found) = (reach_cte(owner_kind), words_cte(owner_kind), search::TERMS_CTE);
    head.push(format!(", {reach}(id, doc) AS ("))
        .push_sql(&union)
        .push(format!(
            "), {words}(id) AS MATERIALIZED (SELECT r.id FROM {reach} r JOIN {found} f ON f.id = r.doc \
             GROUP BY r.id HAVING COUNT(DISTINCT f.term) = {terms}) "
        ));
}

/// One arm's `WHERE`: this face carries a term, the record it belongs to answers everything asked of
/// that side (the terms, the reach, the structural filter), and the arm is one the two axes left standing.
fn hit_where(face: Pred, side: &Option<Pred>, gate: &Option<Pred>) -> Option<Pred> {
    Pred::all([Some(face), side.clone(), gate.clone()].into_iter().flatten())
}

/// Is this arm one the caller's two axes keep (`AMB-D-562`)? `kind` says **which record** the words are
/// on and `face` **which face of it**, and they are judged apart and ANDed — an axis left unnamed keeps
/// everything on it. Because they are a product rather than one mixed narrowing, "the remarks on
/// decisions" is a thing a caller can ask for; a single mixed `--kind` could not express it.
fn kept_by_axes(
    kind: Option<crate::query::SearchKind>,
    want: Option<HitFace>,
    owner_kind: &str,
    face: HitFace,
) -> bool {
    let by_kind = match kind {
        None => true,
        Some(crate::query::SearchKind::Task) => owner_kind == search::DATASET_TASK,
        Some(crate::query::SearchKind::Decision) => owner_kind == search::DATASET_DECISION,
    };
    by_kind && want.is_none_or(|w| w == face)
}

/// What a word search is asked for. The shape [`TaskQuery`] has, for the same reason: everything the read
/// needs is named in one place, and `reach` among them, so a caller cannot forget to declare its scope.
pub struct SearchQuery<'a> {
    pub reach: crate::reach::Reach,
    /// The words, already folded ([`search::terms`]). No terms is no search — not "no constraint".
    pub terms: &'a [String],
    /// The one project to look in — the same slot [`TaskQuery`] carries, and read the same way: the
    /// reach is folded into it here, so an empty slot under a closed reach is that reach's project and
    /// never everything. It narrows **both** sides, because a project is an axis a task and a decision
    /// carry alike (`AMB-D-564`).
    pub project_id: Option<i64>,
    /// The structural narrowing, already read in the grammar of the side it was asked of
    /// ([`crate::query::SearchNarrowing`], `AMB-D-563`) — which is why it narrows one side and says
    /// nothing about the other. The other side is taken out by `kind`, not by this: the caller had to
    /// name the side to be given a vocabulary at all, so the arms are already gated when this is here.
    pub filter: Option<&'a crate::query::SearchNarrowing>,
    /// Today, for the filter's day-relative keys (`due:today` and friends).
    pub today: NaiveDate,
    /// Now, for the filter's `ready:` — the same slot [`TaskQuery`] carries.
    pub now: crate::time::Timestamp,
    /// Which record the words are on, and which face of it — the two axes, kept apart ([`kept_by_axes`]).
    pub kind: Option<crate::query::SearchKind>,
    pub face: Option<HitFace>,
    pub sort: crate::query::SearchSort,
    pub limit: Option<usize>,
    pub offset: usize,
}

/// Every place `terms` are written, as hits (`AMB-D-449`) — the read behind `search`.
///
/// **What a hit is.** One row per (record, face): the task's own title or notes, the decision's title or
/// body, one comment's text on either, a label the task was placed on, or the name of something attached
/// to either — or to one of those comments. The faces are [`search::FACES`]'s to list; this is where each
/// one is said to be a task's or a decision's, which the index itself does not know.
///
/// **Where the AND sits.** Every term has to land on the **record**, on any of its faces, which is the
/// same rule the list filters match by ([`task_text_term`] / [`decision_text_term`]) — so the two mouths
/// can never disagree about whether a word reaches a record (`AMB-D-449`). A face is then shown when it
/// carries *any* of them: a search for two words returns the places each is written, rather than only the
/// places both happen to sit together.
///
/// **What narrows it.** The reach, first and always — folded into `project_id` before it gets here. Then
/// the caller's own: `project_id` again where the caller named one, which narrows both sides alike; a
/// structural `filter`, which lands on the side whose grammar it was written in and is the very predicate
/// that side's own listing narrows by ([`filter_preds`] / [`decision_filter_preds`]); and the two axes —
/// `kind`, which record the words are on, and `face`, which face of it — which between them keep the arms
/// that were asked for ([`kept_by_axes`]).
///
/// **The order arrives with the rows.** The page is cut in SQL, so the sort cannot be something the
/// reader applies to what it was handed. The arms' union has no column names of its own, so the order
/// over it ([`kept_hits`]) names its columns by position, which is the projection's to say
/// ([`Slot::ordinal`]).
pub fn search_hits(conn: &Connection, q: &SearchQuery) -> Result<SearchPage> {
    // No words is no search — and, unlike a filter, not "no constraint": every record's every face is not
    // an answer to "where is this written".
    let terms = q.terms;
    let Some(mut head) = search::terms_head(terms) else {
        return Ok(SearchPage { total_matched: 0, hits: Vec::new() });
    };
    // The scope the arms narrow by: what the caller asked for, with the reach folded in here as well as
    // where it was asked. The fold is idempotent, and doing it at the engine is the same containment
    // `list_task_ids` keeps — a caller that leaves the slot empty gets its bound project, never
    // everything.
    let project_id = q.reach.narrow(q.project_id).map_err(StoreEngineError::OutOfReach)?;
    let started = std::time::Instant::now();

    // Which sides still have an arm standing. A side the caller narrowed away is one whose every arm is
    // gated off, so its sets are made for nobody — and a `MATERIALIZED` set is built when the statement
    // runs, not when a row needs it.
    let sides = Sides::of(q.kind);

    // **One word asks nothing of the record.** The record-level AND is there so that several words may
    // land on a record by different faces and still be one answer; with a single word, an arm whose face
    // carries it *is* the record carrying it — every arm's face is one of the ways the record-level set
    // reaches the record, so the second question can only ever agree with the first. Asking it anyway is
    // what a common word used to cost: one set of every place the word is written, probed once per arm.
    // Which is also the shape a person searches in — the first thing typed is one ordinary word.
    let record_level = terms.len() > 1;

    if record_level {
        push_record_words(&mut head, terms.len(), sides);
    }
    let (task_side, decision_side) = search_sides(q, project_id);
    let arms = HitArms { q, task_side, decision_side };
    let (slots, union) = hit_union(&arms);
    let mut sql = kept_hits(&mut head, &union, &slots, record_level.then_some(sides));

    let total = count_hits(conn, &sql, &head)?;

    sql.push(hit_order(q.sort, &slots))
        .limit(q.limit.map(|n| n as i64).unwrap_or(-1))
        .offset(q.offset as i64);
    sql.with_head(&head);
    let hits = read_hits(conn, &sql, &slots)?;

    crate::perf::record_query("engine.search_hits", total, hits.len(), started.elapsed());
    Ok(SearchPage { total_matched: total, hits })
}

/// The words are looked up **once for the statement**, at its head ([`search::terms_head`]), and every
/// arm asks membership of that (`AMB-D-511`). Fourteen arms put the same words to the same copy, and the
/// statement is built twice over — the count and the page — so a lookup written where it is asked is a
/// walk of the copy per arm, whichever path the term's length takes it down. What each arm means is
/// untouched.
///
/// With several words the record-level set is still needed, and then it goes to the head for the same
/// reason the lookups do: "this record carries every word somewhere" is a walk over six ways in — its own
/// copy, its comments, its labels, the axis behind them, what is attached to it and to those comments —
/// on either record side. Named here, each side's is built once ([`push_words_cte`]). Only for a side that
/// still has an arm standing, which is the gate [`kept_hits`] asks it under too.
fn push_record_words(head: &mut Sql, terms: usize, sides: Sides) {
    if sides.task {
        push_words_cte(head, search::DATASET_TASK, terms, task_word_sets(search::Term::AnyAtHead));
    }
    if sides.decision {
        let sets = decision_word_sets(search::Term::AnyAtHead);
        push_words_cte(head, search::DATASET_DECISION, terms, sets);
    }
}

/// The name the fourteen arms go under at the head, with their columns named by position ([`hit_col`]).
const HIT_CTE: &str = "search_hit";

/// A column of [`HIT_CTE`], by its slot's position. The arms spell their own expressions, so the union
/// has no column names of its own to read; the `WITH` gives it these, and the position ties each to the
/// slot that reads it.
fn hit_col(ordinal: usize) -> String {
    format!("c{ordinal}")
}

/// The hits the search answers with: the arms, put at the head under [`HIT_CTE`], and the record-level
/// AND asked **once, of the rows they found**, where `record_sides` says it is to be asked at all.
///
/// The AND is asked out here rather than inside each arm because of what asking costs the statement, not
/// what it finds. A face is a hit when it carries a term and its record carries them all (`AMB-D-449`);
/// that is the same rows whether the record's half is asked by the arm or of the arm's rows. But SQLite
/// writes a `WITH` name's body out again at every place that names it, and counts what that spells out
/// against a ceiling — so the set named in fourteen arms is the set written fourteen times, and three
/// words were enough to reach it. Named here, each side's set is written once.
///
/// Only the sides that were built are named. A side the caller narrowed away has no set at the head, and a
/// `WITH` name that was never pushed is a table SQLite cannot find — the whole search would fail to
/// prepare rather than the dead side going quiet. Its arms are all gated off, so it has no rows here to
/// keep anyway: the gate that decided whether to build the set is the gate that decides whether to ask it.
fn kept_hits(head: &mut Sql, union: &Sql, slots: &HitSlots, record_sides: Option<Sides>) -> Sql {
    let (_, kind, owner_id, .., text) = slots;
    let columns = (1..=text.ordinal()).map(hit_col).collect::<Vec<_>>().join(", ");
    head.push(format!(", {HIT_CTE}({columns}) AS (")).push_sql(union).push(") ");

    let (kind, owner_id) = (hit_col(kind.ordinal()), hit_col(owner_id.ordinal()));
    let side = |owner_kind: &str| {
        Pred::plain(format!(
            "({kind} = '{owner_kind}' AND {owner_id} IN (SELECT id FROM {}))",
            words_cte(owner_kind)
        ))
    };
    let kept = record_sides.and_then(|sides| {
        Pred::any(
            [
                sides.task.then(|| side(search::DATASET_TASK)),
                sides.decision.then(|| side(search::DATASET_DECISION)),
            ]
            .into_iter()
            .flatten(),
        )
    });
    let mut sql = Sql::new(format!("SELECT * FROM {HIT_CTE}"));
    sql.push_where(kept.as_ref());
    sql
}

/// Which sides still have an arm standing, once `kind` has narrowed. Carried as one value rather than as
/// a flag per side, because every place that asks has to ask for all of them: a side whose set is not
/// built at the head is a side nothing may name ([`kept_hits`]).
#[derive(Clone, Copy)]
struct Sides {
    task: bool,
    decision: bool,
}

impl Sides {
    /// The sides a `--kind` leaves standing — every one of them where it named none.
    fn of(kind: Option<crate::query::SearchKind>) -> Self {
        use crate::query::SearchKind as K;
        Self {
            task: kind.is_none_or(|k| k == K::Task),
            decision: kind.is_none_or(|k| k == K::Decision),
        }
    }
}

/// Everything asked of each side, folded once and cloned into every arm that owns that side: the reach,
/// and the structural narrowing, which lands on the side whose grammar it was written in and is the very
/// predicate that side's own listing narrows by ([`filter_preds`] / [`decision_filter_preds`]), so the two
/// reads cannot come to read one expression differently.
fn search_sides(q: &SearchQuery, project_id: Option<i64>) -> (Option<Pred>, Option<Pred>) {
    // The record-level AND is not here: it is asked once, of the rows the arms found (`kept_hits`).
    // Named in each arm, the set behind it would be written out once per arm.
    let task_filter = match q.filter {
        Some(crate::query::SearchNarrowing::Task(f)) => Some(filter_preds(&TaskQuery {
            reach: q.reach,
            project_id,
            filter: f,
            ids: None,
            text: None,
            pin: None,
            sort: "",
            today: q.today,
            now: q.now,
            limit: None,
            offset: None,
        })),
        _ => None,
    };
    let task_side = Pred::all(
        [
            project_id.map(|pid| Pred::eq(T.project_id, pid)),
            task_filter.and_then(Pred::all),
        ]
        .into_iter()
        .flatten(),
    );

    let decision_filter = match q.filter {
        Some(crate::query::SearchNarrowing::Decision(f)) => Some(decision_filter_preds(f)),
        _ => None,
    };
    let decision_side = Pred::all(
        [
            project_id.map(|pid| Pred::eq(DEC.project_id, pid)),
            decision_filter.and_then(Pred::all),
        ]
        .into_iter()
        .flatten(),
    );

    (task_side, decision_side)
}

/// What every arm of the hit query is handed: the predicate the record behind the arm has to answer, one
/// per side. The words a face is asked about are the head's ([`face_hit`]). Each arm names its own face
/// and owner kind, and everything else it needs is here.
struct HitArms<'a> {
    q: &'a SearchQuery<'a>,
    task_side: Option<Pred>,
    decision_side: Option<Pred>,
}

impl HitArms<'_> {
    /// One arm's `WHERE`: this face carries a term, the record it belongs to answers everything asked of
    /// **its own** side — which is the side its owner kind names, every arm being one record's — and the
    /// arm is one the two axes left standing ([`kept_by_axes`]).
    fn r#where(&self, face_carries: Pred, face: HitFace, owner_kind: &str) -> Option<Pred> {
        let side = match owner_kind {
            search::DATASET_DECISION => &self.decision_side,
            _ => &self.task_side,
        };
        let gate = (!kept_by_axes(self.q.kind, self.q.face, owner_kind, face)).then(Pred::never);
        hit_where(face_carries, side, &gate)
    }
}

/// The fourteen arms, in the order their faces are projected. The first names the row shape the rest are
/// held to ([`HitSlots`]), and the groups are the families of face: a record's own copy, a comment on it,
/// a label it was placed on, and what is attached — to the record, or to one of its comments.
fn hit_union(a: &HitArms) -> (HitSlots, Sql) {
    let union = own_face_arms(a);
    let union = comment_arms(a, union);
    let union = label_arms(a, union);
    let union = attachment_arms(a, union);
    comment_attachment_arms(a, union).into_parts()
}

/// A record's own copy: a task's title and notes, and a decision's title and body.
fn own_face_arms(a: &HitArms) -> Union<HitSlots> {
    const TASK: &str = search::DATASET_TASK;
    const DECISION: &str = search::DATASET_DECISION;

    Union::all(|sel| {
        // A task's title.
        let slots =
            hit_slots(sel, HitFace::Title, TASK, T.id, T.title, None, T.updated_at, T.title.to_sql());
        let mut tail = Sql::from_table(T.table);
        tail.push_where(
            a.r#where(face_hit(TASK, T.id, &["title"]), HitFace::Title, TASK).as_ref(),
        );
        (slots, tail)
    })
    .arm(|sel| {
        // A task's notes.
        let slots =
            hit_slots(sel, HitFace::Body, TASK, T.id, T.title, None, T.updated_at, T.notes.to_sql());
        let mut tail = Sql::from_table(T.table);
        tail.push_where(
            a.r#where(face_hit(TASK, T.id, &["notes"]), HitFace::Body, TASK).as_ref(),
        );
        (slots, tail)
    })
    .arm(|sel| {
        // A decision's title.
        let slots = hit_slots(
            sel,
            HitFace::Title,
            DECISION,
            DEC.id,
            DEC.title,
            None,
            DEC.updated_at,
            DEC.title.to_sql(),
        );
        let mut tail = Sql::from_table(DEC.table);
        tail.push_where(
            a.r#where(face_hit(DECISION, DEC.id, &["title"]), HitFace::Title, DECISION)
                .as_ref(),
        );
        (slots, tail)
    })
    .arm(|sel| {
        // A decision's body.
        let slots = hit_slots(
            sel,
            HitFace::Body,
            DECISION,
            DEC.id,
            DEC.title,
            None,
            DEC.updated_at,
            DEC.body.to_sql(),
        );
        let mut tail = Sql::from_table(DEC.table);
        tail.push_where(
            a.r#where(face_hit(DECISION, DEC.id, &["body"]), HitFace::Body, DECISION)
                .as_ref(),
        );
        (slots, tail)
    })
}

/// A comment on either side — dated by when it was posted, and carried by the record it hangs off.
fn comment_arms(a: &HitArms, union: Union<HitSlots>) -> Union<HitSlots> {
    const TC: col::task_comment::Cols = col::task_comment::of("tc");
    const DC: col::decision_comment::Cols = col::decision_comment::of("dc");
    const TASK: &str = search::DATASET_TASK;
    const DECISION: &str = search::DATASET_DECISION;

    union
        .arm(|sel| {
            // A comment on a task.
            let slots = hit_slots(
                sel,
                HitFace::Comment,
                TASK,
                T.id,
                T.title,
                Some(TC.id),
                TC.created_at,
                TC.text.to_sql(),
            );
            let mut tail = Sql::from_table(TC.table);
            tail.join(T.table, same(T.id, TC.task_id)).push_where(
                a.r#where(
                    face_hit(search::DATASET_TASK_COMMENT, TC.id, &["text"]),
                    HitFace::Comment,
                    TASK,
                )
                .as_ref(),
            );
            (slots, tail)
        })
        .arm(|sel| {
            // A comment on a decision.
            let slots = hit_slots(
                sel,
                HitFace::Comment,
                DECISION,
                DEC.id,
                DEC.title,
                Some(DC.id),
                DC.created_at,
                DC.text.to_sql(),
            );
            let mut tail = Sql::from_table(DC.table);
            tail.join(DEC.table, same(DEC.id, DC.decision_id)).push_where(
                a.r#where(
                    face_hit(search::DATASET_DECISION_COMMENT, DC.id, &["text"]),
                    HitFace::Comment,
                    DECISION,
                )
                .as_ref(),
            );
            (slots, tail)
        })
}

/// A label the record was placed on, and the axis that label is a value of — both reached through the
/// same placement, and both the record's. Four arms, not two: a decision is filed under an axis as well
/// (`AMB-D-781`), and the value it is filed under is one it shares with the tasks, so the same two faces
/// are read once per side through that side's own link table.
fn label_arms(a: &HitArms, union: Union<HitSlots>) -> Union<HitSlots> {
    const DIM: col::dimension::Cols = col::dimension::of("dim");
    const DV: col::dimension_value::Cols = col::dimension_value::of("dv");
    const TASK: &str = search::DATASET_TASK;
    const DECISION: &str = search::DATASET_DECISION;

    union
        .arm(|sel| {
            // The value's name.
            let slots =
                hit_slots(sel, HitFace::Label, TASK, T.id, T.title, None, DV.updated_at, DV.name.to_sql());
            let mut tail = Sql::from_table(TDV.table);
            tail.join(T.table, same(T.id, TDV.task_id))
                .join(DV.table, same(DV.id, TDV.value_id))
                .push_where(
                    a.r#where(
                        face_hit(search::DATASET_DIMENSION_VALUE, DV.id, &["name"]),
                        HitFace::Label,
                        TASK,
                    )
                    .as_ref(),
                );
            (slots, tail)
        })
        .arm(|sel| {
            // The axis behind it.
            let slots =
                hit_slots(sel, HitFace::Label, TASK, T.id, T.title, None, DIM.updated_at, DIM.name.to_sql());
            let mut tail = Sql::from_table(TDV.table);
            tail.join(T.table, same(T.id, TDV.task_id))
                .join(DIM.table, same(DIM.id, TDV.dimension_id))
                .push_where(
                    a.r#where(
                        face_hit(search::DATASET_DIMENSION, DIM.id, &["name"]),
                        HitFace::Label,
                        TASK,
                    )
                    .as_ref(),
                );
            (slots, tail)
        })
        .arm(|sel| {
            // The value a decision is filed under.
            let slots = hit_slots(
                sel,
                HitFace::Label,
                DECISION,
                DEC.id,
                DEC.title,
                None,
                DV.updated_at,
                DV.name.to_sql(),
            );
            let mut tail = Sql::from_table(DDV.table);
            tail.join(DEC.table, same(DEC.id, DDV.decision_id))
                .join(DV.table, same(DV.id, DDV.value_id))
                .push_where(
                    a.r#where(
                        face_hit(search::DATASET_DIMENSION_VALUE, DV.id, &["name"]),
                        HitFace::Label,
                        DECISION,
                    )
                    .as_ref(),
                );
            (slots, tail)
        })
        .arm(|sel| {
            // The axis behind that one.
            let slots = hit_slots(
                sel,
                HitFace::Label,
                DECISION,
                DEC.id,
                DEC.title,
                None,
                DIM.updated_at,
                DIM.name.to_sql(),
            );
            let mut tail = Sql::from_table(DDV.table);
            tail.join(DEC.table, same(DEC.id, DDV.decision_id))
                .join(DIM.table, same(DIM.id, DDV.dimension_id))
                .push_where(
                    a.r#where(
                        face_hit(search::DATASET_DIMENSION, DIM.id, &["name"]),
                        HitFace::Label,
                        DECISION,
                    )
                    .as_ref(),
                );
            (slots, tail)
        })
}

/// Something attached to a record — its name, which is a filename or a url ([`attachment_name`]).
fn attachment_arms(a: &HitArms, union: Union<HitSlots>) -> Union<HitSlots> {
    const TASK: &str = search::DATASET_TASK;
    const DECISION: &str = search::DATASET_DECISION;

    union
        .arm(|sel| {
            // Something attached to a task.
            let slots = hit_slots(
                sel,
                HitFace::Attachment,
                TASK,
                T.id,
                T.title,
                None,
                A.updated_at,
                attachment_name(A),
            );
            let mut tail = Sql::from_table(A.table);
            tail.join(T.table, hangs_off(AttachmentTarget::Task, T.id)).push_where(
                a.r#where(
                    face_hit(search::DATASET_ATTACHMENT, A.id, &["filename", "url"]),
                    HitFace::Attachment,
                    TASK,
                )
                .as_ref(),
            );
            (slots, tail)
        })
        .arm(|sel| {
            // Something attached to a decision.
            let slots = hit_slots(
                sel,
                HitFace::Attachment,
                DECISION,
                DEC.id,
                DEC.title,
                None,
                A.updated_at,
                attachment_name(A),
            );
            let mut tail = Sql::from_table(A.table);
            tail.join(DEC.table, hangs_off(AttachmentTarget::Decision, DEC.id)).push_where(
                a.r#where(
                    face_hit(search::DATASET_ATTACHMENT, A.id, &["filename", "url"]),
                    HitFace::Attachment,
                    DECISION,
                )
                .as_ref(),
            );
            (slots, tail)
        })
}

/// Something pinned to a comment: the record's, by the same reading that puts the comment's own body
/// here — so the hit points at the record, and names the comment it sits under.
fn comment_attachment_arms(a: &HitArms, union: Union<HitSlots>) -> Union<HitSlots> {
    const TC: col::task_comment::Cols = col::task_comment::of("tc");
    const DC: col::decision_comment::Cols = col::decision_comment::of("dc");
    const TASK: &str = search::DATASET_TASK;
    const DECISION: &str = search::DATASET_DECISION;

    union
        .arm(|sel| {
            // Pinned to a comment on a task.
            let slots = hit_slots(
                sel,
                HitFace::Attachment,
                TASK,
                T.id,
                T.title,
                Some(TC.id),
                A.updated_at,
                attachment_name(A),
            );
            let mut tail = Sql::from_table(A.table);
            tail.join(TC.table, hangs_off(AttachmentTarget::TaskComment, TC.id))
                .join(T.table, same(T.id, TC.task_id))
                .push_where(
                    a.r#where(
                        face_hit(search::DATASET_ATTACHMENT, A.id, &["filename", "url"]),
                        HitFace::Attachment,
                        TASK,
                    )
                    .as_ref(),
                );
            (slots, tail)
        })
        .arm(|sel| {
            // Pinned to a comment on a decision.
            let slots = hit_slots(
                sel,
                HitFace::Attachment,
                DECISION,
                DEC.id,
                DEC.title,
                Some(DC.id),
                A.updated_at,
                attachment_name(A),
            );
            let mut tail = Sql::from_table(A.table);
            tail.join(DC.table, hangs_off(AttachmentTarget::DecisionComment, DC.id))
                .join(DEC.table, same(DEC.id, DC.decision_id))
                .push_where(
                    a.r#where(
                        face_hit(search::DATASET_ATTACHMENT, A.id, &["filename", "url"]),
                        HitFace::Attachment,
                        DECISION,
                    )
                    .as_ref(),
                );
            (slots, tail)
        })
}

/// The total, counted over the hits as they stand, before the page is cut from them. The head goes on
/// each statement rather than inside the arms: the lookups are the whole statement's, and the count reads
/// the hits through a derived table, which the head reaches into just the same.
fn count_hits(conn: &Connection, sql: &Sql, head: &Sql) -> Result<usize> {
    let mut counted = Select::new();
    let matched = counted.count_all();
    let mut count = Sql::from_sub(&counted, sql, "hit");
    count.with_head(head);
    let total = conn
        .query_row(count.text(), rusqlite::params_from_iter(count.params()), |r| matched.get(r))
        .map_err(StoreEngineError::from)?;
    Ok(total as usize)
}

/// Newest first within whatever leads: the current context is on the new side of a store that only
/// accumulates. The id breaks the remaining ties so a page boundary never wobbles between two reads. The
/// arms' union is read by position ([`kept_hits`]), which is the projection's to say ([`Slot::ordinal`]).
fn hit_order(sort: crate::query::SearchSort, slots: &HitSlots) -> String {
    let (tier, _, owner_id, _, _, at, _) = slots;
    let (tier_n, at_n, id_n) = (tier.ordinal(), at.ordinal(), owner_id.ordinal());
    match sort {
        crate::query::SearchSort::Face => format!(" ORDER BY {tier_n}, {at_n} DESC, {id_n} DESC"),
        crate::query::SearchSort::Newest => format!(" ORDER BY {at_n} DESC, {tier_n}, {id_n} DESC"),
        crate::query::SearchSort::Oldest => format!(" ORDER BY {at_n}, {tier_n}, {id_n}"),
    }
}

/// The page itself, read back through the slots the arms were held to.
fn read_hits(conn: &Connection, sql: &Sql, slots: &HitSlots) -> Result<Vec<SearchHitRow>> {
    let (tier, kind, owner_id, owner_title, comment_id, at, text) = slots;
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let hits = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok(SearchHitRow {
                // The rank was written by this query, so there is no other face it could name.
                face: HitFace::from_tier(tier.get(r)?).expect("the tier this query projects"),
                owner_kind: kind.get(r)?,
                owner_id: owner_id.get(r)?,
                owner_title: owner_title.get(r)?,
                comment_id: comment_id.get(r)?,
                at: at.get(r)?,
                text: text.get(r)?,
            })
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<SearchHitRow>>>()
        .map_err(StoreEngineError::from)?;
    Ok(hits)
}

/// Where the records a page of hits points at stand: a task's status, priority and classification, and a
/// decision's status, whether it is still being written, and its classification.
///
/// Keyed by record id, not by hit — a record the words reach on three faces is three hits and one entry,
/// which is also why this is not a column of [`search_hits`]: folding it in would read the same task once
/// per face, and the classification is one-to-many on top of that.
pub struct HitStandingRows {
    pub tasks: HashMap<i64, (TaskStatus, Option<Priority>)>,
    /// `(axis, value)` names per task, in axis order — a task sits on as many axes as it was placed on,
    /// and on none at all just as often, so an id absent here is a task with no classification.
    pub labels: HashMap<i64, Vec<(String, String)>>,
    /// `(status, draft)` per decision. The draft rides along because the status cannot stand in for it —
    /// a decision is `decided` from the moment it is saved (`AMB-D-918`).
    pub decisions: HashMap<i64, (DecisionStatus, bool)>,
    /// The same, per decision (`AMB-D-781`). A separate map because the two sides' ids are separate
    /// numberings — one map keyed by id alone would let a task's placement answer for a decision.
    pub decision_labels: HashMap<i64, Vec<(String, String)>>,
}

/// Read that standing for the records a page names, **after** the page has been cut (`AMB-D-567`).
///
/// Four statements, each over an id set the caller already holds, so what is read is bounded by the page
/// and not by the store: a page of twenty reads twenty tasks' rows however many hits the words have in
/// all. That is the whole reason this is a second read rather than more columns on the first — the hit
/// query's own rows are the places a word is written, and there are more of those than there are records.
///
/// The reach rides on the id sets as a predicate, as it does in [`hydrate_task_cards`]: the ids arrive
/// from a scoped query, and this is still the floor under them. An id that hydrates nothing — gone
/// between the two reads, or outside the reach — is simply absent, which is how a face reads "nothing to
/// say about this one" rather than an invented default.
pub fn hit_standings(
    conn: &Connection,
    reach: crate::reach::Reach,
    task_ids: &[i64],
    decision_ids: &[i64],
) -> Result<HitStandingRows> {
    let started = std::time::Instant::now();
    let mut out = HitStandingRows {
        tasks: HashMap::new(),
        labels: HashMap::new(),
        decisions: HashMap::new(),
        decision_labels: HashMap::new(),
    };

    if !task_ids.is_empty() {
        const TA: col::task::Cols = col::task::ALL;
        let mut sel = Select::new();
        let (id, status, priority) = (sel.col(TA.id), sel.col(TA.status), sel.col(TA.priority));
        let mut pred = Pred::is_in(TA.id, task_ids.iter().copied());
        if let Some(pid) = reach.project() {
            pred = pred.and(Pred::eq(TA.project_id, pid));
        }
        let mut sql = Sql::from(&sel, TA.table);
        sql.push_where(Some(&pred));
        let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(sql.params()), |r| {
                Ok((
                    id.get(r)?,
                    card_enum_req(TA.status, status.get(r)?, TaskStatus::parse)?,
                    card_enum_opt(TA.priority, priority.get(r)?, Priority::parse)?,
                ))
            })
            .map_err(StoreEngineError::from)?;
        for row in rows {
            let (id, status, priority) = row.map_err(StoreEngineError::from)?;
            out.tasks.insert(id, (status, priority));
        }
    }

    // Only the tasks that answered above are asked for their labels: an id the reach turned away is one
    // this join must not reach either, and keying off the hydrated set says so once instead of repeating
    // the scope in a second predicate.
    let placed: Vec<i64> = task_ids.iter().copied().filter(|id| out.tasks.contains_key(id)).collect();
    out.labels = hit_classifications(conn, TASK_AXIS_LINK, &placed)?;

    if !decision_ids.is_empty() {
        const DE: col::decision::Cols = col::decision::ALL;
        let mut sel = Select::new();
        let (id, status, draft) = (sel.col(DE.id), sel.col(DE.status), sel.col(DE.draft));
        let mut pred = Pred::is_in(DE.id, decision_ids.iter().copied());
        if let Some(pid) = reach.project() {
            pred = pred.and(Pred::eq(DE.project_id, pid));
        }
        let mut sql = Sql::from(&sel, DE.table);
        sql.push_where(Some(&pred));
        let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(sql.params()), |r| {
                Ok((
                    id.get(r)?,
                    card_enum_req(DE.status, status.get(r)?, DecisionStatus::parse)?,
                    draft.get(r)?,
                ))
            })
            .map_err(StoreEngineError::from)?;
        for row in rows {
            let (id, status, draft) = row.map_err(StoreEngineError::from)?;
            out.decisions.insert(id, (status, draft));
        }
    }

    // The same gate as the tasks': only the decisions the reach let through are asked what they are
    // filed under.
    let filed: Vec<i64> =
        decision_ids.iter().copied().filter(|id| out.decisions.contains_key(id)).collect();
    out.decision_labels = hit_classifications(conn, DECISION_AXIS_LINK, &filed)?;

    let read = out.tasks.len() + out.decisions.len();
    crate::perf::record_query("engine.hit_standings", read, read, started.elapsed());
    Ok(out)
}

/// What a page's records are filed under, in words, read down one side's link table — the statement
/// [`hit_standings`] runs once per side, written once because the two link tables say the same three
/// things and differ only in which record they name ([`AxisLink`], `AMB-D-781`).
///
/// Both joins are inner, as in [`task_classification`]: an assignment whose axis or value is gone names
/// nothing to show. The order is the axis's, so two records read down the same columns.
fn hit_classifications(
    conn: &Connection,
    link: AxisLink,
    ids: &[i64],
) -> Result<HashMap<i64, Vec<(String, String)>>> {
    let mut out: HashMap<i64, Vec<(String, String)>> = HashMap::new();
    if ids.is_empty() {
        return Ok(out);
    }
    const D: col::dimension::Cols = col::dimension::of("d");
    const V: col::dimension_value::Cols = col::dimension_value::of("v");
    let mut sel = Select::new();
    let (owner, axis, value) = (sel.col(link.owner_id), sel.col(D.name), sel.col(V.name));
    let mut sql = Sql::from(&sel, link.table);
    sql.join(D.table, same(D.id, link.dimension_id))
        .join(V.table, same(V.id, link.value_id))
        .push_where(Some(&Pred::is_in(link.owner_id, ids.iter().copied())))
        .order_by([Sort::by(D.order_key), Sort::by(D.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok((owner.get(r)?, axis.get(r)?, value.get(r)?))
        })
        .map_err(StoreEngineError::from)?;
    for row in rows {
        let (owner, axis, value): (i64, String, String) = row.map_err(StoreEngineError::from)?;
        out.entry(owner).or_default().push((axis, value));
    }
    Ok(out)
}

/// The line a record is named by: its title, when it was last written, and where it sits. What a search
/// pins to the top when one of the words was a ref rather than a word ([`crate::query::search`]) — the
/// record itself, which is not something the word index can answer for, since nothing about a record
/// carries the ref it is called by.
pub struct Headline {
    pub title: String,
    pub at: String,
    /// The project the record is in, for the reach to judge. A task may be unplaced; a decision never is.
    pub project_id: Option<i64>,
}

/// The [`Headline`] of one live record — a task or a decision, by the dataset name the search speaks in
/// ([`search::DATASET_TASK`] / [`search::DATASET_DECISION`]). `None` when no live row carries the id, which
/// is how a ref for a record that is gone reads: a word that pins nothing.
pub fn record_headline(conn: &Connection, dataset: &str, id: i64) -> Result<Option<Headline>> {
    let is_task = dataset == search::DATASET_TASK;
    let mut sel = Select::new();
    let sql = if is_task {
        let (title, at, project) = (sel.col(T.title), sel.col(T.updated_at), sel.col(T.project_id));
        let mut sql = Sql::from(&sel, T.table);
        sql.push_where(Some(&Pred::eq(T.id, id)));
        (sql, title, at, project)
    } else {
        let (title, at) = (sel.col(DEC.title), sel.col(DEC.updated_at));
        // A decision's project is `NOT NULL` in the registry; read as optional so both sides of this
        // branch hand back the same row shape.
        let project = sel.col(DEC.project_id.nullable());
        let mut sql = Sql::from(&sel, DEC.table);
        sql.push_where(Some(&Pred::eq(DEC.id, id)));
        (sql, title, at, project)
    };
    let (sql, title, at, project) = sql;
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    stmt.query_row(rusqlite::params_from_iter(sql.params()), |r| {
        Ok(Headline { title: title.get(r)?, at: at.get(r)?, project_id: project.get(r)? })
    })
    .optional()
    .map_err(StoreEngineError::from)
}

/// What an attachment is called, as one expression: the filename it came in under, or the address the
/// link points at. Exactly one of the two is present on any row, so the `COALESCE` is a choice between a
/// value and an absence rather than between two values; the empty string is the third arm only so the
/// column can be read as text whatever the row holds.
fn attachment_name(a: col::attachment::Cols) -> String {
    format!("COALESCE({}, {}, '')", a.filename.to_sql(), a.url.to_sql())
}

/// One decision linked to a task (the reverse of decision→tasks): its conversational number, title and
/// status. Lets `task show` surface the "why" records inline so an agent reads them alongside notes and
/// comments instead of running a separate `decision list` pass.
#[derive(Debug, Clone, serde::Serialize)]
pub struct LinkedDecisionRow {
    /// The decision id — which is the conversational number `D-<id>` itself.
    pub id: i64,
    pub title: String,
    /// Lifecycle status as stored (`decided` / `rejected`).
    pub status: String,
}

/// Live decisions linked to a task, ordered by decision id (the reverse of the decision→tasks links
/// `decision_list` counts). Served from the `decision_task_link` read-model so `task show` can present
/// the linked "why" records without a separate pass.
pub fn decisions_for_task(conn: &Connection, task_id: i64) -> Result<Vec<LinkedDecisionRow>> {
    const D: col::decision::Cols = col::decision::of("d");
    const L: col::decision_task_link::Cols = col::decision_task_link::of("l");
    let mut sel = Select::new();
    let (id, title, status) = (sel.col(D.id), sel.col(D.title), sel.col(D.status));
    let mut sql = Sql::from(&sel, D.table);
    sql.join(L.table, same(L.decision_id, D.id))
        .push_where(Some(&Pred::eq(L.task_id, task_id)))
        .order_by([Sort::by(D.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok(LinkedDecisionRow { id: id.get(r)?, title: title.get(r)?, status: status.get(r)? })
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<LinkedDecisionRow>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// The most tasks one page of the inbox ([`inbox_page`]) or of its archive ([`inbox_archived_page`]) names.
pub const INBOX_PAGE_MAX: usize = 50;

/// One task of the inbox, with what the inbox alone says about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboxItem {
    pub task_id: i64,
    /// When it last came to the human: the newer of its assignment and the AI's newest comment (RFC3339
    /// UTC). `None` where neither is dated.
    pub triggered_at: Option<String>,
    /// The AI has commented since this device last looked at the task.
    pub unread: bool,
}

/// One page of the inbox, and how many tasks the whole of it holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboxPage {
    pub total: usize,
    pub items: Vec<InboxItem>,
}

/// How many tasks the inbox holds, and which of them are to be announced ([`inbox_standing`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboxStanding {
    pub total: usize,
    pub arrivals: Vec<i64>,
}

/// One page of the inbox's archive, and how many tasks the whole of it holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboxArchivedPage {
    pub total: usize,
    pub ids: Vec<i64>,
}

/// **The task is in the inbox**: open, assigned to the human, not archived on this device, and there for
/// one of two reasons — the AI created it and nobody has started it (`AMB-D-315`), or the AI has commented
/// on it (`AMB-D-327`). Having looked at it has no say (`AMB-D-123`). A closed `reach` holds it to the
/// bound project.
fn in_inbox(reach: crate::reach::Reach) -> Pred {
    const C: col::task_comment::Cols = col::task_comment::of("c");
    const IA: col::inbox_archive::Cols = col::inbox_archive::of("ia");
    let handed_over = Pred::eq(T.status, TaskStatus::Todo.as_str())
        .and(Pred::eq(T.created_by_kind, ActorKind::Ai.as_str()));
    let commented = Exists::over(C.table)
        .filter(same(C.task_id, T.id))
        .filter(Pred::eq(C.author_kind, ActorKind::Ai.as_str()))
        .pred();
    let archived = Exists::over(IA.table).filter(same(IA.task_id, T.id)).pred();
    let pred = Pred::eq(T.assignee_kind, ActorKind::Human.as_str())
        .and(still_open(T.status))
        .and(handed_over.or(commented))
        .and(!archived);
    match reach.project() {
        Some(pid) => Pred::eq(T.project_id, pid).and(pred),
        None => pred,
    }
}

/// The inbox's tasks with what its order and its marks are read from: `commented_at`, the AI's newest
/// comment (`NULL` where it has made none), and `last_seen`, when this device last looked at the task.
fn inbox_rows(reach: crate::reach::Reach) -> Sql {
    const C: col::task_comment::Cols = col::task_comment::of("c");
    const RR: col::read_receipt::Cols = col::read_receipt::of("rr");
    let mut newest = Select::new();
    newest.expr::<Option<String>>(format!("MAX({})", C.created_at.to_sql()));
    let by_ai = Pred::plain(format!("{} = '{}'", C.author_kind.to_sql(), ActorKind::Ai.as_str()));
    let mut commented_at = Sql::from(&newest, C.table);
    commented_at.push_where(Some(&same(C.task_id, T.id).and(by_ai)));

    let mut sel = Select::new();
    sel.col(T.id);
    sel.col(T.order_key);
    sel.col(T.assigned_at);
    sel.col(RR.last_seen.nullable());
    sel.expr::<Option<String>>(format!("({}) AS commented_at", commented_at.text()));
    let mut sql = Sql::from(&sel, T.table);
    sql.left_join(RR.table, same(RR.task_id, T.id)).push_where(Some(&in_inbox(reach)));
    sql
}

/// How many tasks the inbox holds.
fn inbox_total(conn: &Connection, reach: crate::reach::Reach) -> Result<usize> {
    let mut sel = Select::new();
    let matched = sel.count_all();
    let mut sql = Sql::from(&sel, T.table);
    sql.push_where(Some(&in_inbox(reach)));
    let total = conn
        .query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| matched.get(r))
        .map_err(StoreEngineError::from)?;
    Ok(total.max(0) as usize)
}

/// **One page of the inbox**, newest first by [`InboxItem::triggered_at`], the undated last. Within one
/// instant the commented tasks come first, by number, then the rest in their projects' order. At most
/// [`INBOX_PAGE_MAX`] tasks whatever `limit` says.
pub fn inbox_page(
    conn: &Connection,
    reach: crate::reach::Reach,
    limit: usize,
    offset: usize,
) -> Result<InboxPage> {
    // SQLite's two-argument `MAX` is `NULL` as soon as either side is, so each side is read as empty first.
    const TRIGGERED_AT: &str =
        "NULLIF(MAX(COALESCE(g.assigned_at, ''), COALESCE(g.commented_at, '')), '')";
    const G: col::task::Cols = col::task::of("g");
    let started = std::time::Instant::now();
    let total = inbox_total(conn, reach)?;

    let mut sel = Select::new();
    let (id, triggered_at) = (sel.col(G.id), sel.expr::<Option<String>>(TRIGGERED_AT));
    let unread = sel.pred(Pred::plain(
        "(g.commented_at IS NOT NULL AND (g.last_seen IS NULL OR g.commented_at > g.last_seen))",
    ));
    let mut sql = Sql::from_sub(&sel, &inbox_rows(reach), "g");
    sql.order_by([
        Sort::expr(TRIGGERED_AT).desc(),
        Sort::expr("g.commented_at IS NULL"),
        Sort::expr("CASE WHEN g.commented_at IS NULL THEN COALESCE(g.order_key, '') ELSE '' END"),
        Sort::by(G.id),
    ])
    .limit(limit.min(INBOX_PAGE_MAX) as i64)
    .offset(offset as i64);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let items = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok(InboxItem { task_id: id.get(r)?, triggered_at: triggered_at.get(r)?, unread: unread.get(r)? })
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<InboxItem>>>()
        .map_err(StoreEngineError::from)?;
    crate::perf::record_query("engine.inbox_page", total, items.len(), started.elapsed());
    Ok(InboxPage { total, items })
}

/// **How many tasks the inbox holds, and which of them this device has yet to announce** (`AMB-D-310`), by
/// number and with no card read.
///
/// A task is to be announced when it is not in `mailbox_notified` and what brought it is newer than the
/// device's last look at it, or it was never looked at. What brought it is the AI's newest comment where
/// there is one, and the assignment otherwise: a commented task that has been read stays silent however
/// late it was assigned.
pub fn inbox_standing(conn: &Connection, reach: crate::reach::Reach) -> Result<InboxStanding> {
    const G: col::task::Cols = col::task::of("g");
    const MN: col::mailbox_notified::Cols = col::mailbox_notified::of("mn");
    let started = std::time::Instant::now();
    let total = inbox_total(conn, reach)?;

    let not_looked_at = Pred::plain(
        "(g.last_seen IS NULL OR COALESCE(g.commented_at, g.assigned_at) > g.last_seen)",
    );
    let announced = Exists::over(MN.table).filter(same(MN.task_id, G.id)).pred();
    let mut sel = Select::new();
    let id = sel.col(G.id);
    let mut sql = Sql::from_sub(&sel, &inbox_rows(reach), "g");
    sql.push_where(Some(&not_looked_at.and(!announced))).order_by([Sort::by(G.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let arrivals = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| id.get(r))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<i64>>>()
        .map_err(StoreEngineError::from)?;
    crate::perf::record_count_query("engine.inbox_standing", total, started.elapsed());
    Ok(InboxStanding { total, arrivals })
}

/// **One page of the tasks archived from the inbox on this device**, highest number first. A row whose task
/// is gone is neither named nor counted. At most [`INBOX_PAGE_MAX`] tasks whatever `limit` says.
pub fn inbox_archived_page(
    conn: &Connection,
    reach: crate::reach::Reach,
    limit: usize,
    offset: usize,
) -> Result<InboxArchivedPage> {
    const IA: col::inbox_archive::Cols = col::inbox_archive::of("ia");
    let started = std::time::Instant::now();
    let scope = reach.project().map(|pid| Pred::eq(T.project_id, pid));
    let archived = |sel: &Select| {
        let mut sql = Sql::from(sel, IA.table);
        sql.join(T.table, same(T.id, IA.task_id)).push_where(scope.as_ref());
        sql
    };

    let mut counted = Select::new();
    let matched = counted.count_all();
    let count = archived(&counted);
    let total = conn
        .query_row(count.text(), rusqlite::params_from_iter(count.params()), |r| matched.get(r))
        .map_err(StoreEngineError::from)?
        .max(0) as usize;

    let mut sel = Select::new();
    let id = sel.col(IA.task_id);
    let mut sql = archived(&sel);
    sql.order_by([Sort::by(IA.task_id).desc()])
        .limit(limit.min(INBOX_PAGE_MAX) as i64)
        .offset(offset as i64);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let ids = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| id.get(r))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<i64>>>()
        .map_err(StoreEngineError::from)?;
    crate::perf::record_query("engine.inbox_archived_page", total, ids.len(), started.elapsed());
    Ok(InboxArchivedPage { total, ids })
}

/// One state a page of decisions can be narrowed to. Only two of them are a status: the unfinished writing
/// is a flag (`AMB-D-918`) and being superseded is an edge (`AMB-D-410`), so a decision can be in more than
/// one at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecisionState {
    Draft,
    Decided,
    Rejected,
    Superseded,
}

impl DecisionState {
    fn pred(self) -> Pred {
        match self {
            DecisionState::Draft => Pred::eq(DEC.draft, true),
            DecisionState::Decided => Pred::eq(DEC.status, DecisionStatus::Decided.as_str()),
            DecisionState::Rejected => Pred::eq(DEC.status, DecisionStatus::Rejected.as_str()),
            DecisionState::Superseded => superseded(DEC),
        }
    }
}

/// The order a page of decisions comes in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecisionOrder {
    /// Newest created first, and the later number first among those created at one moment.
    CreatedDesc,
    NumberDesc,
    NumberAsc,
    /// By the moment it was decided, or created where it never was. Decisions level on that come in
    /// [`DecisionOrder::CreatedDesc`]'s order, in both directions.
    DecidedDesc,
    DecidedAsc,
}

impl DecisionOrder {
    fn keys(self) -> Vec<Sort> {
        let newest = [Sort::by(DEC.created_at).desc(), Sort::by(DEC.id).desc()];
        let decided = Sort::expr(format!(
            "COALESCE(NULLIF({}, ''), {})",
            DEC.decided_at.to_sql(),
            DEC.created_at.to_sql()
        ));
        match self {
            DecisionOrder::CreatedDesc => newest.into(),
            DecisionOrder::NumberDesc => vec![Sort::by(DEC.id).desc()],
            DecisionOrder::NumberAsc => vec![Sort::by(DEC.id)],
            DecisionOrder::DecidedDesc => [decided.desc()].into_iter().chain(newest).collect(),
            DecisionOrder::DecidedAsc => [decided].into_iter().chain(newest).collect(),
        }
    }
}

/// A page of one project's decisions — [`TaskQuery`]'s counterpart. The page is cut by the query itself,
/// not by the caller.
pub struct DecisionQuery<'a> {
    /// How far this read may see. A project outside it is refused (`out_of_reach`), not answered with an
    /// empty page.
    pub reach: crate::reach::Reach,
    pub project_id: i64,
    /// Already-parsed and resolved filter. Its words ([`crate::query::DecisionFilter::text`]) are not read
    /// here: the words searched for are `text`.
    pub filter: &'a crate::query::DecisionFilter,
    /// Only the decisions in **any** of these states, on top of the filter; empty = no such narrowing. The
    /// filter grammar names one status at a time and ANDs its keys, so this set has a slot of its own.
    pub states: &'a [DecisionState],
    /// Only these decisions, on top of the rest — what a word search found. `None` = no such narrowing; an
    /// **empty** slice is a search that found nothing, and matches nothing.
    pub ids: Option<&'a [i64]>,
    /// Only the decisions these words match, on top of the rest: every word, each on any face of the
    /// decision. `None` or blank = no such narrowing.
    pub text: Option<&'a str>,
    /// The decision named by its number: let in beside `ids` and `text` and put first, whatever the order.
    /// The project, the filter and the states hold it like any other, and without `ids` or `text` it changes
    /// the order alone.
    pub pin: Option<i64>,
    pub order: DecisionOrder,
    /// Page size; `None` = no limit (all rows from `offset`), `Some(0)` = the count alone.
    pub limit: Option<usize>,
    /// Rows to skip.
    pub offset: usize,
}

/// One page of a project's decisions: how many match (before paging) and the page's ids in order. What a
/// face draws of them is read for the page at once, by [`decision_card_rows`] and
/// [`dimension_assignments_of_decisions`].
pub struct DecisionPage {
    pub total_matched: usize,
    pub ids: Vec<i64>,
}

/// Run a [`DecisionQuery`]: the narrowing, the order and the page are all the SQL's, so no more ids are
/// read out than the page holds, and the total is counted rather than read.
pub fn decision_page(conn: &Connection, q: &DecisionQuery) -> Result<DecisionPage> {
    q.reach
        .check(&crate::idref::project(q.project_id), Some(q.project_id))
        .map_err(StoreEngineError::OutOfReach)?;
    let started = std::time::Instant::now();
    // One predicate for both statements: the count and the page cannot come to ask different questions.
    let pred = Pred::all(
        [Pred::eq(DEC.project_id, q.project_id)]
            .into_iter()
            .chain(found_or_pinned(DEC.id, q.ids, q.text, decision_text_term, q.pin))
            .chain(Pred::any(q.states.iter().map(|s| s.pred())))
            .chain(decision_filter_preds(q.filter)),
    );

    let mut counted = Select::new();
    let matched = counted.count_all();
    let mut count = Sql::from(&counted, DEC.table);
    count.push_where(pred.as_ref());
    let total: usize = conn
        .query_row(count.text(), rusqlite::params_from_iter(count.params()), |r| matched.get(r))
        .map_err(StoreEngineError::from)? as usize;

    // `LIMIT -1` = no limit; `OFFSET` skips.
    let mut sel = Select::new();
    let id = sel.col(DEC.id);
    let mut page = Sql::from(&sel, DEC.table);
    page.push_where(pred.as_ref())
        .order_by(pinned_first(q.pin, DEC.id).into_iter().chain(q.order.keys()))
        .limit(q.limit.map(|n| n as i64).unwrap_or(-1))
        .offset(q.offset as i64);
    let mut stmt = conn.prepare(page.text()).map_err(StoreEngineError::from)?;
    let ids = stmt
        .query_map(rusqlite::params_from_iter(page.params()), |r| id.get(r))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<i64>>>()
        .map_err(StoreEngineError::from)?;

    // `limit 0` is a count-only read (returned = 0 is the design), so the complexity ratio is dropped and
    // only the time budget is measured — the same reason as in `list_task_ids`.
    if q.limit == Some(0) {
        crate::perf::record_count_query("engine.decision_page", total, started.elapsed());
    } else {
        crate::perf::record_query("engine.decision_page", total, ids.len(), started.elapsed());
    }
    Ok(DecisionPage { total_matched: total, ids })
}

/// How many decisions [`decision_edge_candidates`] offers at once.
pub const EDGE_CANDIDATES: usize = 50;

/// The decisions an edge can be drawn to from `decision_id`: those of its own project, newest created
/// first, at most [`EDGE_CANDIDATES`]. Left out are the decision itself and every decision it already has an
/// edge with, whichever of the two drew it: a pair holds one edge, so drawing another would only rewrite its
/// kind. They are left out before the cut, so they take no place among the ones offered.
///
/// `text`, trimmed, narrows to the decisions whose ref (`AMB-D-<n>`) or title contains it, case aside; blank
/// narrows nothing. It is one string, spaces and all, and not the words of the word search: the picker finds
/// a decision by what its row shows.
///
/// Each comes as a whole card, because superseding one warns of the decisions standing on it. A decision
/// that is not there has no candidates.
pub fn decision_edge_candidates(
    conn: &Connection,
    reach: crate::reach::Reach,
    decision_id: i64,
    text: &str,
) -> Result<Vec<DecisionCardRow>> {
    let Some(project_id) = decision_project(conn, decision_id)? else {
        return Ok(Vec::new());
    };
    reach
        .check(&crate::idref::decision(decision_id), Some(project_id))
        .map_err(StoreEngineError::OutOfReach)?;
    let started = std::time::Instant::now();
    const E: col::decision_edge::Cols = col::decision_edge::of("e");
    let linked = Pred::is_in_any(
        DEC.id,
        [
            IdSet::of(E.table, E.target_decision_id).filter(Pred::eq(E.decision_id, decision_id)),
            IdSet::of(E.table, E.decision_id).filter(Pred::eq(E.target_decision_id, decision_id)),
        ],
    );
    let pred = Pred::all(
        [Pred::eq(DEC.project_id, project_id), Pred::ne(DEC.id, decision_id), !linked]
            .into_iter()
            .chain(ref_or_title_contains(text)),
    );

    let mut sel = Select::new();
    let id = sel.col(DEC.id);
    let mut sql = Sql::from(&sel, DEC.table);
    sql.push_where(pred.as_ref())
        .order_by(DecisionOrder::CreatedDesc.keys())
        .limit(EDGE_CANDIDATES as i64);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let ids = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| id.get(r))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<i64>>>()
        .map_err(StoreEngineError::from)?;
    let mut cards = decision_card_rows(conn, &ids)?;
    let found: Vec<DecisionCardRow> = ids.iter().filter_map(|id| cards.remove(id)).collect();
    crate::perf::record_query("engine.decision_edge_candidates", ids.len(), found.len(), started.elapsed());
    Ok(found)
}

/// `text` is part of the decision's ref or of its title, case aside; `None` when it is blank. Both sides are
/// folded by `str::to_lowercase` ([`FOLD_CASE`]), and `instr` takes every character of it literally.
fn ref_or_title_contains(text: &str) -> Option<Pred> {
    let text = text.trim().to_lowercase();
    if text.is_empty() {
        return None;
    }
    let prefix = crate::idref::prefix(crate::idref::RefKind::Decision).to_lowercase();
    let in_ref = Pred::raw(
        format!("instr(? || {}, ?) > 0", DEC.id.to_sql()),
        vec![prefix.into(), text.clone().into()],
    );
    let in_title = Pred::raw(format!("instr({FOLD_CASE}({}), ?) > 0", DEC.title.to_sql()), vec![text.into()]);
    Some(in_ref.or(in_title))
}

/// One live decision for the unbounded `decision list` read, with the project name resolved (LEFT
/// JOIN, live project only) and the linked-task count pre-computed. The query layer rebuilds a
/// partial `Decision` from these fields to reuse the query layer's own filter and sort, then maps to
/// a `DecisionCompact` via [`crate::view::decision_compact_with`]. `number`/`decided_at` are nullable;
/// `decided_at`/`created_at` are the stored `to_rfc3339_z` form, parsed back to a `Timestamp` by the
/// caller. `body` is carried only because the word narrowing reads it (title OR body).
pub struct DecisionRow {
    pub id: i64,
    pub project_id: i64,
    /// Live project name, or `None` when there is no such project (the card renders no
    /// `project` ref in that case).
    pub project_name: Option<String>,
    pub title: String,
    pub body: String,
    /// `DecisionStatus` as snake_case wire text (decided/rejected).
    pub status: String,
    /// Whether the writing is still unfinished (`AMB-D-918`) — what `draft:` on `decision list` asks.
    pub draft: bool,
    /// The live decisions that superseded this one, in the order the edges were drawn — the reverse view
    /// `decision show` carries, brought down onto the list row. Whether it was replaced is read off this
    /// alone (`AMB-D-410`), so there is no second field to come to disagree with it.
    pub superseded_by: Vec<i64>,
    pub decided_at: Option<String>,
    pub created_at: String,
    /// Links to tasks (live links to live tasks).
    pub linked_task_count: usize,
}

/// Every live supersession, keyed by the decision it overturned — `target id → successor ids`, in the
/// order the edges were drawn. Read once for a whole listing, which is what keeps [`decision_list`] free
/// of a seek per row; the same reverse view [`decision_reverse_edges`] serves one decision at a time.
/// `project_id` narrows it to the rows the listing itself carries, so the map never outgrows them, and
/// liveness is the source join exactly as in [`superseded`] — a dangling edge is no supersession here
/// either, because its target is not a row.
fn supersessions(conn: &Connection, project_id: Option<i64>) -> Result<HashMap<i64, Vec<i64>>> {
    const E: col::decision_edge::Cols = col::decision_edge::of("e");
    const S: col::decision::Cols = col::decision::of("s");
    const TD: col::decision::Cols = col::decision::of("t");
    let mut sel = Select::new();
    let (target, source) = (sel.col(E.target_decision_id), sel.col(S.id));
    let mut wheres = vec![word(E.kind, crate::model::DecisionEdgeKind::Supersedes.as_str())];
    if let Some(pid) = project_id {
        wheres.push(Pred::eq(TD.project_id, pid));
    }
    let pred = Pred::all(wheres);
    let mut sql = Sql::from(&sel, E.table);
    sql.join(S.table, same(S.id, E.decision_id))
        .join(TD.table, same(TD.id, E.target_decision_id))
        .push_where(pred.as_ref())
        .order_by([Sort::by(E.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok((target.get(r)?, source.get(r)?))
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<(i64, i64)>>>()
        .map_err(StoreEngineError::from)?;
    let mut out: HashMap<i64, Vec<i64>> = HashMap::new();
    for (target, source) in rows {
        out.entry(target).or_default().push(source);
    }
    Ok(out)
}

/// The decisions (optionally scoped to one project) for `decision list`, served from the read-model
/// `decision` table — project name and linked-task count fold in by SQL rather than costing a pass
/// per decision. Rows are returned unordered: the query layer applies the status/text/project filter
/// and the sort over the bounded set. A closed `reach` fills the scope when the caller named none, and
/// refuses another project.
pub fn decision_list(
    conn: &Connection,
    reach: crate::reach::Reach,
    project_id: Option<i64>,
) -> Result<Vec<DecisionRow>> {
    let project_id = reach.narrow(project_id).map_err(StoreEngineError::OutOfReach)?;
    const D: col::decision::Cols = col::decision::of("d");
    const P: col::project::Cols = col::project::of("p");
    const L: col::decision_task_link::Cols = col::decision_task_link::of("l");
    let mut sel = Select::new();
    let (id, pid, title, body) = (sel.col(D.id), sel.col(D.project_id), sel.col(D.title), sel.col(D.body));
    // `p.name` is `NOT NULL` in the registry, but this is a `LEFT JOIN`: a decision whose project is
    // gone yields no project row at all, and the column comes back `NULL`. The outer join is what makes
    // it optional, not the column — so it is the registry's column, widened (`Col::nullable`).
    let project_name = sel.col(P.name.nullable());
    let status = sel.col(D.status);
    let draft = sel.col(D.draft);
    let (decided_at, created_at) = (sel.col(D.decided_at), sel.col(D.created_at));
    let linked_task_count = sel.count_of(
        Count::over(L.table)
            .join(T.table, same(T.id, L.task_id))
            .filter(same(L.decision_id, D.id)),
    );
    // Who overturned each row, read in one pass beside the rows themselves.
    let successors = supersessions(conn, project_id)?;
    let scope = project_id.map(|pid| Pred::eq(D.project_id, pid));
    let mut sql = Sql::from(&sel, D.table);
    // Returned in `id` order: the caller's sort is stable, so this is what breaks its ties.
    sql.left_join(P.table, same(P.id, D.project_id))
        .push_where(scope.as_ref())
        .order_by([Sort::by(D.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let map_row = |r: &Row| {
        let id = id.get(r)?;
        Ok(DecisionRow {
            id,
            project_id: pid.get(r)?,
            project_name: project_name.get(r)?,
            title: title.get(r)?,
            body: body.get(r)?,
            status: status.get(r)?,
            draft: draft.get(r)?,
            superseded_by: successors.get(&id).cloned().unwrap_or_default(),
            decided_at: decided_at.get(r)?,
            created_at: created_at.get(r)?,
            linked_task_count: linked_task_count.get(r)? as usize,
        })
    };
    // The scope's bind travels with its fragment, so the statement needs no arm per "does it have a
    // `WHERE`" — the values are whatever the predicate carried.
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), map_row)
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<DecisionRow>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// Full detail for one decision (`decision show`), served from the read-model `decision` table. The
/// query layer ([`crate::query::decision_detail`]) assembles a `view::DecisionDetail` from this row: the
/// decision is fetched by id (a row exists ⇒ it is live);
/// `project_name` is live-only (LEFT JOIN); `edges` carries both directions of the decision→decision
/// edges ([`decision_edges`]) — forward for any liveness (a `None` title = a dangling target, left for the
/// face to fill in), reverse over live decisions only; `decided_by_name` carries the decider token for any
/// liveness; and `linked_tasks` are live links to live tasks, ordered by link id, each with its title and
/// status. `None` when no row carries this id.
pub struct DecisionDetailRow {
    pub id: i64,
    pub project_id: i64,
    pub project_name: Option<String>,
    pub title: String,
    pub body: String,
    pub status: String,
    /// Whether the writing is still unfinished (`AMB-D-918`). It is read beside `status` and not off
    /// it: the two say different things, and since the acceptance was folded away `status` alone
    /// cannot tell a decision still being written from one that is settled.
    pub draft: bool,
    /// The decision→decision edges, both directions.
    pub edges: DecisionEdges,
    pub decided_at: Option<String>,
    pub decided_by_id: Option<String>,
    /// The same facet token as [`DecisionDetailRow::decided_by_id`], read from the same column: there is
    /// nobody to look up, so this is set exactly when the id is, and `None` only for a decision no one has
    /// decided yet.
    pub decided_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    /// Live links to live tasks, ordered by link id.
    pub linked_tasks: Vec<LinkedTaskRow>,
}

/// One task at the far end of a link — a task a decision produced, or a task on either side of a
/// dependency — with its status, so "is that work still open?" is answerable from this end alone.
pub struct LinkedTaskRow {
    pub id: i64,
    pub title: String,
    /// The task's stored status ([`TaskStatus`]'s spelling), parsed by the caller.
    pub status: String,
}

pub fn decision_detail(conn: &Connection, decision_id: i64) -> Result<Option<DecisionDetailRow>> {
    let started = std::time::Instant::now();
    const D: col::decision::Cols = col::decision::of("d");
    const P: col::project::Cols = col::project::of("p");
    let mut sel = Select::new();
    let (id, pid) = (sel.col(D.id), sel.col(D.project_id));
    // `NOT NULL` in the registry, `NULL` through this `LEFT JOIN` when the project is gone — see
    // `decision_list`.
    let project_name = sel.col(P.name.nullable());
    let (title, body, status) = (sel.col(D.title), sel.col(D.body), sel.col(D.status));
    let draft = sel.col(D.draft);
    // `decided_by` is TEXT (a name string, not an fk), read into both fields.
    let (decided_at, decided_by) = (sel.col(D.decided_at), sel.col(D.decided_by));
    let (created_at, updated_at) = (sel.col(D.created_at), sel.col(D.updated_at));
    let mut sql = Sql::from(&sel, D.table);
    sql.left_join(P.table, same(P.id, D.project_id))
        .push_where(Some(&Pred::eq(D.id, decision_id)));
    let row = conn
        .query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| {
            Ok(DecisionDetailRow {
                id: id.get(r)?,
                project_id: pid.get(r)?,
                project_name: project_name.get(r)?,
                title: title.get(r)?,
                body: body.get(r)?,
                status: status.get(r)?,
                draft: draft.get(r)?,
                // The edges are two indexed seeks of their own (`decision_edges`), filled below.
                edges: DecisionEdges::default(),
                decided_at: decided_at.get(r)?,
                decided_by_id: decided_by.get(r)?,
                decided_by_name: decided_by.get(r)?,
                created_at: created_at.get(r)?,
                updated_at: updated_at.get(r)?,
                linked_tasks: Vec::new(),
            })
        })
        .optional()
        .map_err(StoreEngineError::from)?;
    let mut row = match row {
        Some(r) => r,
        None => return Ok(None),
    };
    const L: col::decision_task_link::Cols = col::decision_task_link::of("l");
    const T: col::task::Cols = col::task::of("t");
    let mut linked = Select::new();
    let (lid, ltitle, lstatus) = (linked.col(T.id), linked.col(T.title), linked.col(T.status));
    let mut sql = Sql::from(&linked, L.table);
    sql.join(T.table, same(T.id, L.task_id))
        .push_where(Some(&Pred::eq(L.decision_id, decision_id)))
        .order_by([Sort::by(L.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    row.linked_tasks = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok(LinkedTaskRow { id: lid.get(r)?, title: ltitle.get(r)?, status: lstatus.get(r)? })
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<LinkedTaskRow>>>()
        .map_err(StoreEngineError::from)?;
    row.edges = decision_edges(conn, decision_id)?;
    crate::perf::record_query("engine.decision_detail", 1, row.linked_tasks.len(), started.elapsed());
    Ok(Some(row))
}

/// Where a task sits, as carried by [`TaskDetailRow`]. `project_name` is live-only (LEFT JOIN; the
/// caller renders a missing name as "").
pub struct PlacementRow {
    pub project_id: i64,
    pub project_name: Option<String>,
    pub order_key: String,
}

/// The task's placement, with the live-only project name. Placement is task-held, so this yields nothing
/// for an unplaced (inbox) task and one row otherwise — the shape a detail row and a card both carry.
fn placement_of(conn: &Connection, task_id: i64) -> Result<Option<PlacementRow>> {
    Ok(placements_of(conn, &[task_id])?.remove(&task_id))
}

/// [`placement_of`] for a set of tasks in one query, keyed by task id. An unplaced task has no entry.
fn placements_of(conn: &Connection, task_ids: &[i64]) -> Result<HashMap<i64, PlacementRow>> {
    const T: col::task::Cols = col::task::of("t");
    const P: col::project::Cols = col::project::of("p");
    let mut sel = Select::new();
    let task_id = sel.col(T.id);
    // Neither optionality here is the column's own: `project_id` is nullable in the registry and the
    // `WHERE` below is what makes it present, while `p.name` is `NOT NULL` there and the `LEFT JOIN` is
    // what can leave it absent. Both are the registry's columns, restated by the query that knows.
    let project_id = sel.col(T.project_id.required());
    let project_name = sel.col(P.name.nullable());
    let order_key = sel.col(T.order_key);
    let pred = Pred::is_in(T.id, task_ids.iter().copied()).and(Pred::is_not_null(T.project_id));
    let mut sql = Sql::from(&sel, T.table);
    sql.left_join(P.table, same(P.id, T.project_id)).push_where(Some(&pred));
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok((
                task_id.get(r)?,
                PlacementRow {
                    project_id: project_id.get(r)?,
                    project_name: project_name.get(r)?,
                    order_key: order_key.get(r)?.unwrap_or_default(),
                },
            ))
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<HashMap<i64, PlacementRow>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// The tasks of one project that name a **folder that is not there any more** (`AMB-D-648`): their
/// `at_binding_id` answers to no binding row at all, which is what unbinding the folder leaves behind.
/// Ascending, and empty when every named folder still exists.
///
/// The question is deliberately about the row's *existence* and not about which project owns it. A task
/// whose folder was unbound has a place that cannot come back — the id is retired, so re-binding the same
/// path issues a new one — and clearing it is honest. A task whose id belongs to another project's folder
/// (a `task move` left it behind) is a different case: nothing was destroyed, so the read reports the task
/// as naming no folder ([`crate::query::task_detail`]) and the column is left alone.
pub fn tasks_with_a_gone_folder(conn: &Connection, project_id: i64) -> Result<Vec<i64>> {
    const T: col::task::Cols = col::task::of("t");
    const B: col::binding_project_dir::Cols = col::binding_project_dir::of("b");
    let mut sel = Select::new();
    let id = sel.col(T.id);
    let still_bound = Exists::over(B.table).filter(same(B.id, T.at_binding_id)).pred();
    let pred = Pred::eq(T.project_id, project_id)
        .and(Pred::is_not_null(T.at_binding_id))
        .and(!still_bound);
    let mut sql = Sql::from(&sel, T.table);
    sql.push_where(Some(&pred)).order_by([Sort::by(T.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| id.get(r))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<i64>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// The triggers of one project's automations that name a **folder that is not there any more**
/// (`AMB-D-1284`), ascending — [`tasks_with_a_gone_folder`]'s question, asked of the folder a trigger
/// files its task in.
pub fn triggers_with_a_gone_folder(conn: &Connection, project_id: i64) -> Result<Vec<i64>> {
    const T: col::automation_trigger::Cols = col::automation_trigger::ALL;
    const A: col::automation::Cols = col::automation::of("a");
    const B: col::binding_project_dir::Cols = col::binding_project_dir::of("b");
    let of_project = Exists::over(A.table)
        .filter(same(A.id, T.automation_id).and(Pred::eq(A.project_id, project_id)))
        .pred();
    let still_bound = Exists::over(B.table).filter(same(B.id, T.at_binding_id)).pred();
    select_ids(conn, T.id, Some(&Pred::is_not_null(T.at_binding_id).and(of_project).and(!still_bound)))
}

/// Open blockers: live dependency → a blocker that has not ended, in dependency-`id` order, with title and
/// status. `ready` is this being empty (and no unsettled premise) — the same predicate the `ready:` filter applies.
fn open_blockers(conn: &Connection, task_id: i64) -> Result<Vec<LinkedTaskRow>> {
    Ok(open_blockers_of(conn, &[task_id])?.remove(&task_id).unwrap_or_default())
}

/// [`open_blockers`] for a set of tasks in one query, keyed by task id; each list keeps dependency-`id`
/// order. A task with no open blocker has no entry.
fn open_blockers_of(conn: &Connection, task_ids: &[i64]) -> Result<HashMap<i64, Vec<LinkedTaskRow>>> {
    const D: col::task_dependency::Cols = col::task_dependency::of("d");
    const B: col::task::Cols = col::task::of("b");
    let mut sel = Select::new();
    let (holder, bid, btitle, bstatus) = (sel.col(D.task_id), sel.col(B.id), sel.col(B.title), sel.col(B.status));
    let pred = Pred::is_in(D.task_id, task_ids.iter().copied()).and(still_open(B.status));
    let mut sql = Sql::from(&sel, D.table);
    sql.join(B.table, same(B.id, D.blocked_by_id))
        .push_where(Some(&pred))
        .order_by([Sort::by(D.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let mut rows = stmt.query(rusqlite::params_from_iter(sql.params())).map_err(StoreEngineError::from)?;
    let mut out: HashMap<i64, Vec<LinkedTaskRow>> = HashMap::new();
    while let Some(r) = rows.next().map_err(StoreEngineError::from)? {
        out.entry(holder.get(r)?).or_default().push(LinkedTaskRow {
            id: bid.get(r)?,
            title: btitle.get(r)?,
            status: bstatus.get(r)?,
        });
    }
    Ok(out)
}

/// Every task one task is directly tied to by a dependency, **ended or not**, each list in
/// dependency-`id` order.
pub struct TaskDependenciesRow {
    /// The tasks this one waits on.
    pub blockers: Vec<LinkedTaskRow>,
    /// The tasks that wait on this one.
    pub dependents: Vec<LinkedTaskRow>,
}

/// Both ends of one task's dependencies, with the status of each task named. Unlike [`open_blockers`] it
/// keeps the ended ones, so it says how the work is connected and is no answer to whether the task is
/// `ready`. `None` when the task does not exist.
pub fn task_dependencies(conn: &Connection, task_id: i64) -> Result<Option<TaskDependenciesRow>> {
    let started = std::time::Instant::now();
    const T: col::task::Cols = col::task::ALL;
    const D: col::task_dependency::Cols = col::task_dependency::of("d");
    if !exists_row(conn, T.id, &Pred::eq(T.id, task_id))? {
        return Ok(None);
    }
    let blockers = tasks_across_dependency(conn, D.task_id, D.blocked_by_id, task_id)?;
    let dependents = tasks_across_dependency(conn, D.blocked_by_id, D.task_id, task_id)?;
    let n = blockers.len() + dependents.len();
    crate::perf::record_query("engine.task_dependencies", n, n, started.elapsed());
    Ok(Some(TaskDependenciesRow { blockers, dependents }))
}

/// The tasks in the `far` column of the dependencies whose `near` column is `task_id`, in
/// dependency-`id` order. Both columns are `task_dependency`'s under the alias `d`.
fn tasks_across_dependency(
    conn: &Connection,
    near: Col<Int, NotNull>,
    far: Col<Int, NotNull>,
    task_id: i64,
) -> Result<Vec<LinkedTaskRow>> {
    const D: col::task_dependency::Cols = col::task_dependency::of("d");
    const T: col::task::Cols = col::task::of("t");
    let mut sel = Select::new();
    let (id, title, status) = (sel.col(T.id), sel.col(T.title), sel.col(T.status));
    let mut sql = Sql::from(&sel, D.table);
    sql.join(T.table, same(T.id, far))
        .push_where(Some(&Pred::eq(near, task_id)))
        .order_by([Sort::by(D.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok(LinkedTaskRow { id: id.get(r)?, title: title.get(r)?, status: status.get(r)? })
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<LinkedTaskRow>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// What premises a task acquired **after its current status began** — the read behind `AMB-D-366`'s
/// "surface". Each field lists the premises that moved since [`crate::model::Task::status_changed_at`]
/// *and* still bear on readiness: blockers that have not ended, and linked decisions that are unsettled.
/// That conjunction is deliberate — `D-366` scopes a "premise change" to exactly what **silently drops
/// `ready`**, so an edge onto an already-done task, or a link onto a settled decision, is not one (it never
/// moved `ready`). The same [`still_open`] and [`unsettled_premise`] predicates the `ready:` filter and
/// [`task_detail`] apply are reused here, so the detection cannot drift from what actually blocks.
///
/// **Two ways a premise moves**, and both are read (`AMB-D-373`): one is *drawn* at the task after the
/// status began (the two `added_*` fields), the other was there all along and *stopped being settled* under
/// the holder — a decision reopened out of `accepted`, which drops `ready` just as silently as a new link
/// does. Detaching a premise is neither: it is a hard delete ([`crate::ops::dependency::remove`],
/// [`crate::ops::decision::unlink`]) that leaves no row to date — and a removal lifts `ready`, never drops
/// it, so it falls outside the scope above regardless.
///
/// **What dates a premise is an intent column, never a record one** (`AMB-D-372`): the edge's
/// [`established_at`](crate::model::TaskDependency::established_at), the link's
/// [`linked_at`](crate::model::DecisionTaskLink::linked_at), and the decision edge's
/// [`drawn_at`](crate::model::DecisionEdge::drawn_at), each fixed when the row was written. Their
/// `created_at` holds the same instant, but a record column is one an out-of-band batch, migration or
/// restore may rewrite — and the moment it moved, this judgement would misfire on rows nobody touched.
pub struct PremiseChangeRow {
    /// Not-done blockers whose edge was added after the status began (blocker id + title), in edge-`id`
    /// order.
    pub added_blockers: Vec<(i64, String)>,
    /// Unsettled decisions linked after the status began (decision id + title), in link-`id` order.
    pub added_decisions: Vec<(i64, String)>,
    /// Decisions linked to this task that **stopped being settled** after the status began — reopened out
    /// of `accepted` (dated by the decision's own status clock) or superseded (dated by the `supersedes`
    /// edge's) — as decision id + title, in link-`id` order. Disjoint from `added_decisions`: a decision
    /// that arrived after the status began is reported once, as the link it is.
    pub reopened_decisions: Vec<(i64, String)>,
    /// Values ordered before the task's own, on an axis whose values are stages, that were **reopened**
    /// after the status began and are still open (`AMB-D-990`) — as axis name + value name, axis in the
    /// project's order and value in the axis's own. A reservation is never taken back for one, so this is
    /// how its holder learns the stage before theirs is not over after all. Dated by the value's own
    /// [`closed_changed_at`](crate::model::DimensionValue::closed_changed_at).
    pub reopened_values: Vec<(i64, String, String)>,
}

impl PremiseChangeRow {
    /// Whether any premise moved after the status began — the bare "has it changed?" bit `D-366` asks for,
    /// leaving *how strongly to react* to the caller.
    pub fn any(&self) -> bool {
        !self.added_blockers.is_empty()
            || !self.added_decisions.is_empty()
            || !self.reopened_decisions.is_empty()
            || !self.reopened_values.is_empty()
    }
}

/// Detect premises acquired after a task's current status began (`AMB-D-366`). `None` when the task does
/// not exist; an empty [`PremiseChangeRow`] when it does but was never stamped (a store predating the
/// `status_changed_at` column — nothing to compare against). Read-only: the reaction is the caller's.
///
/// A premise whose own intent column is unset is quiet for the same reason, from the other side: `NULL > ?`
/// is not true, so an edge, a link, or a decision whose clock no write and no backfill ever set reads as
/// predating the task's. Erring quiet on an undatable premise is the safe side — the loud side would warn on
/// every row of a store restored from a snapshot old enough to lack the column.
pub fn premise_change_since(conn: &Connection, task_id: i64) -> Result<Option<PremiseChangeRow>> {
    let started = std::time::Instant::now();
    let Some(t) = task(conn, task_id)? else {
        return Ok(None);
    };
    let Some(since) = t.status_changed_at else {
        // No status clock (older store) — there is no instant to compare a premise's age against.
        return Ok(Some(PremiseChangeRow {
            added_blockers: Vec::new(),
            added_decisions: Vec::new(),
            reopened_decisions: Vec::new(),
            reopened_values: Vec::new(),
        }));
    };
    // Columns store the `to_rfc3339_z` form (fixed-width UTC), so a lexicographic `>` is chronological.
    let since = since.to_rfc3339_z();

    // Blockers added after the status began that have not ended.
    let added_blockers = {
        const D: col::task_dependency::Cols = col::task_dependency::of("d");
        const B: col::task::Cols = col::task::of("b");
        let mut sel = Select::new();
        let (bid, btitle) = (sel.col(B.id), sel.col(B.title));
        let pred = Pred::eq(D.task_id, task_id)
            .and(still_open(B.status))
            .and(Pred::cmp(D.established_at, ">", since.clone()));
        let mut sql = Sql::from(&sel, D.table);
        sql.join(B.table, same(B.id, D.blocked_by_id)).push_where(Some(&pred)).order_by([Sort::by(D.id)]);
        let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(sql.params()), |r| Ok((bid.get(r)?, btitle.get(r)?)))
            .map_err(StoreEngineError::from)?
            .collect::<rusqlite::Result<Vec<(i64, String)>>>()
            .map_err(StoreEngineError::from)?;
        rows
    };

    // Decisions linked after the status began that are unsettled.
    let added_decisions = {
        const L: col::decision_task_link::Cols = col::decision_task_link::of("l");
        const DC: col::decision::Cols = col::decision::of("dc");
        let mut sel = Select::new();
        let (did, dtitle) = (sel.col(DC.id), sel.col(DC.title));
        let pred = Pred::eq(L.task_id, task_id)
            .and(unsettled_premise(DC))
            .and(Pred::cmp(L.linked_at, ">", since.clone()));
        let mut sql = Sql::from(&sel, L.table);
        sql.join(DC.table, same(DC.id, L.decision_id)).push_where(Some(&pred)).order_by([Sort::by(L.id)]);
        let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(sql.params()), |r| Ok((did.get(r)?, dtitle.get(r)?)))
            .map_err(StoreEngineError::from)?
            .collect::<rusqlite::Result<Vec<(i64, String)>>>()
            .map_err(StoreEngineError::from)?;
        rows
    };

    // Linked decisions that stopped being settled after the status began (`AMB-D-373`). The link may be
    // older than the reservation — what is dated here is the premise's *own* clock, not the link's. A
    // decision the query above already named is dropped: the link is the earlier, more informative fact,
    // and one premise deserves one line.
    //
    // Two ways a premise stops being settled, and `unsettled_premise` holds for both, so both are dated
    // here or the axis is half deaf. A **reopen** out of `accepted` moves the decision's status clock, the
    // mirror of the task's own. A **supersession** moves nothing on the premise: the old row is never
    // rewritten, because being superseded is an edge and not a status — so it is dated by the edge's own
    // intent column instead, the third of the three (`AMB-D-372`).
    let reopened_decisions = {
        const L: col::decision_task_link::Cols = col::decision_task_link::of("l");
        const DC: col::decision::Cols = col::decision::of("dc");
        let mut sel = Select::new();
        let (did, dtitle) = (sel.col(DC.id), sel.col(DC.title));
        let pred = Pred::eq(L.task_id, task_id).and(unsettled_premise(DC)).and(
            Pred::cmp(DC.status_changed_at, ">", since.clone()).or(superseded_since(DC, since.clone())),
        );
        let mut sql = Sql::from(&sel, L.table);
        sql.join(DC.table, same(DC.id, L.decision_id)).push_where(Some(&pred)).order_by([Sort::by(L.id)]);
        let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(sql.params()), |r| Ok((did.get(r)?, dtitle.get(r)?)))
            .map_err(StoreEngineError::from)?
            .collect::<rusqlite::Result<Vec<(i64, String)>>>()
            .map_err(StoreEngineError::from)?;
        rows.into_iter().filter(|(id, _)| !added_decisions.iter().any(|(a, _)| a == id)).collect::<Vec<_>>()
    };

    // Values the task waits on again because they were reopened after the status began (`AMB-D-990`). The
    // join and the wait are `waiting_on_values`' own, so a value named here is one the task would be
    // refused a reservation for today; what this adds is the date, read off the value's own clock.
    //
    // **`>=`, where every other premise here says `>`.** The clocks count whole seconds, so a reopen in the
    // reservation's own second would read as before it. Here that cannot be: a value that is open, ahead
    // of the task's own on a sequential axis, refuses the reservation, so one open now and stamped in
    // that second was reopened after it. The other premises have no such guard to lean on.
    let reopened_values = {
        let (link, axis, own, before) = WAITING_ON_ORDER;
        let mut sel = Select::new();
        let (axis_id, axis_name, value_name) = (sel.col(axis.id), sel.col(axis.name), sel.col(before.name));
        let pred = Pred::eq(link.task_id, task_id)
            .and(waits_on_order(axis, own, before))
            .and(Pred::cmp(before.closed_changed_at, ">=", since));
        let mut sql = Sql::from(&sel, link.table);
        sql.join(axis.table, same(axis.id, link.dimension_id))
            .join(own.table, same(own.id, link.value_id))
            .join(before.table, same(before.dimension_id, link.dimension_id))
            .push_where(Some(&pred))
            .order_by([Sort::by(axis.order_key), Sort::by(before.order_key)]);
        let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(sql.params()), |r| {
                Ok((axis_id.get(r)?, axis_name.get(r)?, value_name.get(r)?))
            })
            .map_err(StoreEngineError::from)?
            .collect::<rusqlite::Result<Vec<(i64, String, String)>>>()
            .map_err(StoreEngineError::from)?;
        rows
    };

    let n = added_blockers.len() + added_decisions.len() + reopened_decisions.len() + reopened_values.len();
    crate::perf::record_query("engine.premise_change_since", n, n, started.elapsed());
    Ok(Some(PremiseChangeRow { added_blockers, added_decisions, reopened_decisions, reopened_values }))
}

/// Comments posted **after a task's current status began** (`AMB-D-963`), oldest first — what a holder has
/// not read yet, since a session reads a task's comments when it reserves it and not again. `None` when the
/// task does not exist; empty when it was never stamped (a store predating the `status_changed_at` column —
/// nothing to compare against), the same as [`premise_change_since`]. Read-only, and blind to what the
/// status is: the caller reads it *before* the transition it reports on, because the transition moves the
/// clock this compares against.
///
/// Dated by `posted_at`, never `created_at` (`AMB-D-372`). A comment whose `posted_at` no write and no
/// backfill ever set reads as predating the status, for the reason an undated premise does: `NULL > ?` is
/// not true, and erring quiet is the safe side.
pub fn comments_since(conn: &Connection, task_id: i64) -> Result<Option<Vec<CommentRow>>> {
    let started = std::time::Instant::now();
    let Some(t) = task(conn, task_id)? else {
        return Ok(None);
    };
    let Some(since) = t.status_changed_at else {
        return Ok(Some(Vec::new()));
    };
    const C: col::task_comment::Cols = col::task_comment::of("c");
    let mut sel = Select::new();
    let (id, author_kind, text, created_at, edited_at) =
        (sel.col(C.id), sel.col(C.author_kind), sel.col(C.text), sel.col(C.created_at), sel.col(C.edited_at));
    // Columns store the `to_rfc3339_z` form (fixed-width UTC), so a lexicographic `>` is chronological.
    let pred = Pred::eq(C.task_id, task_id).and(Pred::cmp(C.posted_at, ">", since.to_rfc3339_z()));
    let mut sql = Sql::from(&sel, C.table);
    sql.push_where(Some(&pred)).order_by([Sort::by(C.posted_at), Sort::by(C.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok(CommentRow {
                id: id.get(r)?,
                author_kind: author_kind.get(r)?,
                text: text.get(r)?,
                created_at: created_at.get(r)?,
                edited_at: edited_at.get(r)?,
            })
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<CommentRow>>>()
        .map_err(StoreEngineError::from)?;
    crate::perf::record_query("engine.comments_since", rows.len(), rows.len(), started.elapsed());
    Ok(Some(rows))
}

/// How many comments the task carries — the count a detail row and a card both show.
fn comment_count(conn: &Connection, task_id: i64) -> Result<usize> {
    Ok(comment_counts(conn, &[task_id])?.remove(&task_id).unwrap_or(0))
}

/// [`comment_count`] for a set of tasks in one `GROUP BY` query, keyed by task id. A task with no
/// comment has no entry.
fn comment_counts(conn: &Connection, task_ids: &[i64]) -> Result<HashMap<i64, usize>> {
    const C: col::task_comment::Cols = col::task_comment::ALL;
    let mut sel = Select::new();
    let task_id = sel.col(C.task_id);
    let count = sel.count_all();
    let mut sql = Sql::from(&sel, C.table);
    sql.push_where(Some(&Pred::is_in(C.task_id, task_ids.iter().copied())))
        .group_by([C.task_id.to_sql()]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| Ok((task_id.get(r)?, count.get(r)? as usize)))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<HashMap<i64, usize>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// Full detail for one task (`task show`), served from the read-model with one indexed query per part
/// instead of a scan per part. The query layer ([`crate::query::task_detail`]) parses the text fields and
/// assembles a `view::TaskDetail`; what this row promises is that the task is fetched by id (a row
/// exists ⇒ it is live, so a deleted task is `None` here and `show` reports "no such task"), that
/// `placement` is where the task sits (absent when it is unplaced) with the live-only project name, that `blocked_by` are the live blockers that have not ended, in dependency-`id` order
/// with their titles and `blocked_by_decisions` the live, unsettled linked decisions (`ready` is derived
/// as both being empty), and that `num_comments` is the live comment count.
pub struct TaskDetailRow {
    pub id: i64,
    pub title: String,
    pub notes: String,
    pub subtype: String,
    pub status: String,
    pub completed_at: Option<String>,
    pub created_by_kind: Option<String>,
    pub assignee_kind: Option<String>,
    pub start: Option<crate::model::Schedule>,
    pub due: Option<crate::model::Schedule>,
    pub priority: Option<String>,
    /// Whether the creation is still unfinished — the fourth premise of `ready` (`AMB-D-553`), read
    /// straight off the row like `status`.
    pub draft: bool,
    /// The binding row this task names as the folder it is worked in (`AMB-D-648`), read straight off the
    /// row. It is an id and nothing more here — which folder it answers to is the query layer's to resolve
    /// (`crate::query::task_detail`), against the folders the task's own project offers.
    pub at_binding_id: Option<i64>,
    /// The role this task is worked under, read straight off the row. Its name is the query layer's to
    /// read (`crate::query::task_detail`).
    pub role_id: Option<i64>,
    pub created_at: String,
    pub updated_at: String,
    pub placement: Option<PlacementRow>,
    /// The live blockers that have not ended, in dependency-`id` order.
    pub blocked_by: Vec<LinkedTaskRow>,
    /// `(id, title)` of live dependents that have not ended (this task is their blocker), in dependency-`id`
    /// order — the reverse of `blocked_by` (what finishing this task would unblock).
    pub blocks: Vec<(i64, String)>,
    /// `(id, title)` of the unsettled decisions linked to this task, in link-`id` order — a task cannot
    /// be reserved while one of them is unsettled.
    pub blocked_by_decisions: Vec<(i64, String)>,
    /// The values ordered before the task's own that are not closed yet ([`waiting_on_values`]).
    pub waiting_on_values: Vec<crate::view::WaitingOnValue>,
    pub num_comments: usize,
}

pub fn task_detail(conn: &Connection, task_id: i64) -> Result<Option<TaskDetailRow>> {
    let started = std::time::Instant::now();
    const T: col::task::Cols = col::task::of("t");
    let mut sel = Select::new();
    let (id, title, notes) = (sel.col(T.id), sel.col(T.title), sel.col(T.notes));
    let (subtype, status, completed_at) = (sel.col(T.subtype), sel.col(T.status), sel.col(T.completed_at));
    let (created_by_kind, assignee_kind) = (sel.col(T.created_by_kind), sel.col(T.assignee_kind));
    let (start_on, due_on, priority) = (sel.col(T.start_on), sel.col(T.due_on), sel.col(T.priority));
    let (start_at, due_at) = (sel.col(T.start_at), sel.col(T.due_at));
    let (draft, at_binding_id, role_id) = (sel.col(T.draft), sel.col(T.at_binding_id), sel.col(T.role_id));
    let (created_at, updated_at) = (sel.col(T.created_at), sel.col(T.updated_at));
    let mut sql = Sql::from(&sel, T.table);
    sql.push_where(Some(&Pred::eq(T.id, task_id)));
    let row = conn
        .query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| {
            Ok(TaskDetailRow {
                id: id.get(r)?,
                title: title.get(r)?,
                notes: notes.get(r)?,
                subtype: subtype.get(r)?,
                status: status.get(r)?,
                completed_at: completed_at.get(r)?,
                created_by_kind: created_by_kind.get(r)?,
                assignee_kind: assignee_kind.get(r)?,
                start: parse_card_schedule(start_on.get(r)?, start_at.get(r)?)?,
                due: parse_card_schedule(due_on.get(r)?, due_at.get(r)?)?,
                priority: priority.get(r)?,
                draft: draft.get(r)?,
                at_binding_id: at_binding_id.get(r)?,
                role_id: role_id.get(r)?,
                created_at: created_at.get(r)?,
                updated_at: updated_at.get(r)?,
                placement: None,
                blocked_by: Vec::new(),
                blocks: Vec::new(),
                blocked_by_decisions: Vec::new(),
                waiting_on_values: Vec::new(),
                num_comments: 0,
            })
        })
        .optional()
        .map_err(StoreEngineError::from)?;
    let mut row = match row {
        Some(r) => r,
        None => return Ok(None),
    };

    row.placement = placement_of(conn, task_id)?;
    row.blocked_by = open_blockers(conn, task_id)?;

    // Dependents (reverse of `blocked_by`): live dependency → a live task that has not ended and has this task as
    // its blocker, in dependency-`id` order, with title (what finishing this task would unblock).
    {
        const D: col::task_dependency::Cols = col::task_dependency::of("d");
        let mut sel = Select::new();
        let (tid, ttitle) = (sel.col(T.id), sel.col(T.title));
        let pred = Pred::eq(D.blocked_by_id, task_id).and(still_open(T.status));
        let mut sql = Sql::from(&sel, D.table);
        sql.join(T.table, same(T.id, D.task_id))
            .push_where(Some(&pred))
            .order_by([Sort::by(D.id)]);
        let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
        row.blocks = stmt
            .query_map(rusqlite::params_from_iter(sql.params()), |r| {
                Ok((tid.get(r)?, ttitle.get(r)?))
            })
            .map_err(StoreEngineError::from)?
            .collect::<rusqlite::Result<Vec<(i64, String)>>>()
            .map_err(StoreEngineError::from)?;
    }

    // Unsettled premises: live link → live, `unsettled_premise` decision, in link-`id` order, with
    // title. `ready` requires this to be empty as well as `blocked_by`.
    {
        const L: col::decision_task_link::Cols = col::decision_task_link::of("l");
        const DC: col::decision::Cols = col::decision::of("dc");
        let mut sel = Select::new();
        let (did, dtitle) = (sel.col(DC.id), sel.col(DC.title));
        let pred = Pred::eq(L.task_id, task_id).and(unsettled_premise(DC));
        let mut sql = Sql::from(&sel, L.table);
        sql.join(DC.table, same(DC.id, L.decision_id))
            .push_where(Some(&pred))
            .order_by([Sort::by(L.id)]);
        let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
        row.blocked_by_decisions = stmt
            .query_map(rusqlite::params_from_iter(sql.params()), |r| {
                Ok((did.get(r)?, dtitle.get(r)?))
            })
            .map_err(StoreEngineError::from)?
            .collect::<rusqlite::Result<Vec<(i64, String)>>>()
            .map_err(StoreEngineError::from)?;
    }

    row.waiting_on_values = waiting_on_values(conn, [task_id])?.remove(&task_id).unwrap_or_default();
    row.num_comments = comment_count(conn, task_id)?;

    crate::perf::record_query("engine.task_detail", 1, usize::from(row.placement.is_some()), started.elapsed());
    Ok(Some(row))
}

/// One actor (assignee / creator) on a GUI card. An actor **is** its facet, so `kind` is the stored facet
/// string (`human`/`ai`) and `name` is that facet's default label ([`facet_display`]), which the GUI
/// overrides from `config`.
pub struct CardActor {
    /// The actor facet (`human`/`ai`; None when there is none).
    pub kind: Option<String>,
    pub name: String,
}

/// The default display label for an actor facet string (`human`/`ai`). The read layer emits the facet's
/// default label; the GUI overrides it from `config.human_name`/`ai_name`.
fn facet_display(kind: Option<&str>) -> String {
    match kind {
        Some("ai") => crate::config::default_ai_name(None),
        _ => crate::config::default_human_name(None),
    }
}

/// Everything a GUI task card (`TaskCardDto`) needs, read for a page of ids at once off the indexed
/// read-model ([`task_card_rows`]) so a page of cards costs O(result) instead of a full-store pass per
/// tick. What one row carries: the task's placement (absent when it is unplaced), open blockers (id,
/// title and status), the live comment count, the values it is classified by, and the actors with fallback-to-id
/// names. The command layer derives the top-level project id, `is_mine`/`is_my_other_session`, and
/// `ready` (= `blocked_by` and `blocked_by_decisions` both empty).
pub struct TaskCardRow {
    pub id: i64,
    pub title: String,
    pub notes: String,
    pub status: String,
    pub priority: Option<String>,
    pub due: Option<crate::model::Schedule>,
    /// The declared start, as stored. It rides along unread against a clock, the way `due` does: whether
    /// the start has come is [`crate::view::not_started_until`]'s to say, and the surface asks it against
    /// its own `today` and `now` rather than the row freezing an answer.
    pub start: Option<crate::model::Schedule>,
    /// Whether the creation is still unfinished — the fourth premise of `ready` (`AMB-D-553`). Unlike
    /// `start` it needs no reading against a clock: the stage a creation is at is stored, so the row
    /// carries the answer itself.
    pub draft: bool,
    pub completed_at: Option<String>,
    pub assignee: Option<CardActor>,
    pub created_by: Option<CardActor>,
    /// The role this task is worked under, by its id, or `None` for none.
    pub role_id: Option<i64>,
    /// Where the task sits; absent when it is unplaced (inbox).
    pub placement: Option<PlacementRow>,
    /// The live blockers that have not ended, in dependency-`id` order.
    pub blocked_by: Vec<LinkedTaskRow>,
    pub num_comments: usize,
    /// Live links to live decisions that motivate this task, in link-`id` order (`ref` = `AMB-D-n`) — the
    /// reverse of [`DecisionCardRow::linked_tasks`].
    pub linked_decisions: Vec<DecisionCardRef>,
    /// The subset of `linked_decisions` that is unsettled. Together with `blocked_by` this decides
    /// `ready` (both empty ⇒ ready), mirroring [`reserve_blockers`].
    pub blocked_by_decisions: Vec<DecisionCardRef>,
    /// The values ordered before the task's own that are not closed yet ([`waiting_on_values`]) — the
    /// fifth premise of `ready`.
    pub waiting_on_values: Vec<crate::view::WaitingOnValue>,
    /// The `(dimension_id, value_id)` pairs the task is classified by, every value it has on every axis
    /// ([`dimension_assignments_of_tasks`]). Which axes a card draws, and in what order, is the surface's
    /// to say.
    pub dimension_values: Vec<(i64, i64)>,
    /// When the row was written, and when it was last written to (RFC3339 UTC, as stored). Carried for
    /// the reader alone — how long a task has been sitting there is a question nothing else on the card
    /// answers. Never a judgement input: what a face may decide from is an intent column (`AMB-D-372`).
    pub created_at: String,
    pub updated_at: String,
}

/// Hydrate one GUI task card from the read-model (see [`TaskCardRow`]); `None` when no row carries
/// this id. The one-id case of [`task_card_rows`].
pub fn task_card_row(conn: &Connection, task_id: i64) -> Result<Option<TaskCardRow>> {
    Ok(task_card_rows(conn, &[task_id])?.remove(&task_id))
}

/// Hydrate a set of GUI task cards from the read-model (see [`TaskCardRow`]), keyed by task id; an id
/// no row carries has no entry. Each part of a card is one indexed query over the whole set, so a page
/// of cards costs a fixed handful of queries however many cards it holds — not a handful per card.
/// What a card carries in order (blockers by dependency id, decisions by link id, classification values by
/// assignment id) is the order a single card read gives.
pub fn task_card_rows(conn: &Connection, task_ids: &[i64]) -> Result<HashMap<i64, TaskCardRow>> {
    let started = std::time::Instant::now();
    const T: col::task::Cols = col::task::of("t");
    let mut sel = Select::new();
    let (id, title, notes, status) = (sel.col(T.id), sel.col(T.title), sel.col(T.notes), sel.col(T.status));
    let (priority, due_on, completed_at) = (sel.col(T.priority), sel.col(T.due_on), sel.col(T.completed_at));
    let (start_on, draft) = (sel.col(T.start_on), sel.col(T.draft));
    let (due_at, start_at) = (sel.col(T.due_at), sel.col(T.start_at));
    let (assignee, creator) = (sel.col(T.assignee_kind), sel.col(T.created_by_kind));
    let (created_at, updated_at) = (sel.col(T.created_at), sel.col(T.updated_at));
    let role_id = sel.col(T.role_id);
    let mut sql = Sql::from(&sel, T.table);
    sql.push_where(Some(&Pred::is_in(T.id, task_ids.iter().copied())));
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let mut rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            let assignee_kind = assignee.get(r)?;
            let created_by_kind = creator.get(r)?;
            let row = TaskCardRow {
                id: id.get(r)?,
                title: title.get(r)?,
                notes: notes.get(r)?,
                status: status.get(r)?,
                priority: priority.get(r)?,
                due: parse_card_schedule(due_on.get(r)?, due_at.get(r)?)?,
                start: parse_card_schedule(start_on.get(r)?, start_at.get(r)?)?,
                draft: draft.get(r)?,
                completed_at: completed_at.get(r)?,
                assignee: assignee_kind
                    .map(|k| CardActor { name: facet_display(Some(&k)), kind: Some(k) }),
                created_by: created_by_kind
                    .map(|k| CardActor { name: facet_display(Some(&k)), kind: Some(k) }),
                role_id: role_id.get(r)?,
                created_at: created_at.get(r)?,
                updated_at: updated_at.get(r)?,
                placement: None,
                blocked_by: Vec::new(),
                num_comments: 0,
                linked_decisions: Vec::new(),
                blocked_by_decisions: Vec::new(),
                waiting_on_values: Vec::new(),
                dimension_values: Vec::new(),
            };
            Ok((row.id, row))
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<HashMap<i64, TaskCardRow>>>()
        .map_err(StoreEngineError::from)?;
    if rows.is_empty() {
        return Ok(rows);
    }
    // Only the ids a row came back for: the parts below need not be asked about ids that are not there.
    let found: Vec<i64> = rows.keys().copied().collect();

    let mut placements = placements_of(conn, &found)?;
    let mut blockers = open_blockers_of(conn, &found)?;
    let mut comments = comment_counts(conn, &found)?;
    let mut waiting = waiting_on_values(conn, found.iter().copied())?;
    let mut classified = dimension_assignments_of_tasks(conn, &found)?;

    // Live links → live decisions, in link-`id` order, each with its `D-n` ref (the reverse of
    // `decision_card_row`'s linked_tasks).
    // The `unsettled_premise` ones are also the premises that hold `ready` down, so that predicate
    // rides along as a column and splits the list in one pass — it is *not* "status is not accepted":
    // a decision another one supersedes is accepted and still blocks.
    {
        const L: col::decision_task_link::Cols = col::decision_task_link::of("l");
        const DC: col::decision::Cols = col::decision::of("dc");
        let mut sel = Select::new();
        let (holder, did, dtitle) = (sel.col(L.task_id), sel.col(DC.id), sel.col(DC.title));
        // The shared predicate rides along as a selected column, carrying whatever binds it has
        // (`Select::pred`) — the card splits its links into blocked/linked in one pass.
        let unsettled_col = sel.pred(unsettled_premise(DC));
        let mut sql = Sql::from(&sel, L.table);
        sql.join(DC.table, same(DC.id, L.decision_id))
            .push_where(Some(&Pred::is_in(L.task_id, found.iter().copied())))
            .order_by([Sort::by(L.id)]);
        let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
        let mut links = stmt.query(rusqlite::params_from_iter(sql.params())).map_err(StoreEngineError::from)?;
        while let Some(r) = links.next().map_err(StoreEngineError::from)? {
            let task_id: i64 = holder.get(r)?;
            let Some(row) = rows.get_mut(&task_id) else { continue };
            let id = did.get(r)?;
            // Live decision (`DC.title` off the join), so the title is always there.
            let d = DecisionCardRef { id, name: Some(dtitle.get(r)?), display_ref: Some(crate::idref::decision(id)) };
            if unsettled_col.get(r)? {
                row.blocked_by_decisions.push(DecisionCardRef {
                    id: d.id,
                    name: d.name.clone(),
                    display_ref: d.display_ref.clone(),
                });
            }
            row.linked_decisions.push(d);
        }
    }

    for (task_id, row) in rows.iter_mut() {
        row.placement = placements.remove(task_id);
        row.blocked_by = blockers.remove(task_id).unwrap_or_default();
        row.num_comments = comments.remove(task_id).unwrap_or(0);
        row.waiting_on_values = waiting.remove(task_id).unwrap_or_default();
        row.dimension_values = classified.remove(task_id).unwrap_or_default();
    }
    crate::perf::record_query("engine.task_card_rows", task_ids.len(), rows.len(), started.elapsed());
    Ok(rows)
}

/// A cross-entity reference on a GUI decision card: the target's id, display name, and conversational
/// ref (`AMB-D-n` for a decision, `AMB-T-n` for a task; `None` for projects/users — they have no such ref).
/// The number each ref is composed from is looked up by id, so a card costs no scan per target.
pub struct DecisionCardRef {
    pub id: i64,
    /// `None` when a forward edge dangles (a supersedes / amends / builds_on target no longer live), so
    /// its title cannot be read. The face composes the placeholder; core holds no display string.
    pub name: Option<String>,
    pub display_ref: Option<String>,
}

/// One premise on a GUI decision card: the `builds_on` target, plus the successor that has overturned it
/// (`AMB-D-n`), or `None` while the premise still holds. Currency is not carried separately — it *is* the
/// emptiness of `superseded_by`, a derived projection and never a stored flag.
pub struct DecisionCardPremise {
    pub decision: DecisionCardRef,
    pub superseded_by: Option<String>,
}

/// Everything a GUI decision card (`DecisionDto`) needs, read by id off the indexed read-model — the
/// decision counterpart of [`TaskCardRow`]. What one row carries: the live-only project name, the
/// decision's edges both ways (a forward target of any liveness, `name` left `None` when it dangles; a
/// reverse one live only), the decider's token, and the live links to live tasks — each cross-ref carrying
/// its `AMB-D-n`/`AMB-T-n` ref. `decided_at`/`created_at` are the stored rfc3339 strings, which the caller
/// re-normalizes through `Timestamp` before display.
pub struct DecisionCardRow {
    pub id: i64,
    pub title: String,
    pub body: String,
    pub status: String,
    /// Whether the writing is still unfinished (`AMB-D-918`) — what the decision pane reads to decide
    /// which doors to draw, the same flag `draft:` asks for on `decision list`.
    pub draft: bool,
    pub decided_at: Option<String>,
    pub created_at: String,
    /// When this decision last changed in any way — an edit to the body, and a status transition alike
    /// (`Decision::updated_at`). Not "when the body was rewritten": accepting one moves it too.
    pub updated_at: String,
    /// The owning project; `None` when the project is not live.
    pub project: Option<ProjectRef>,
    /// The decisions this one replaced (any liveness; `ref` = `AMB-D-n`). A set, not a single target: one
    /// decision may supersede several.
    pub supersedes: Vec<DecisionCardRef>,
    /// The live decisions that replaced this one (reverse edges; `ref` = `AMB-D-n`).
    pub superseded_by: Vec<DecisionCardRef>,
    /// The decisions this one amends (any liveness; `ref` = `AMB-D-n`). Unlike `supersedes`, an amend
    /// draws no claim that the target was replaced — read the two together.
    pub amends: Vec<DecisionCardRef>,
    /// The live decisions that amend this one (reverse edges; `ref` = `AMB-D-n`).
    pub amended_by: Vec<DecisionCardRef>,
    /// The premises this decision stands on (`builds_on`; any liveness, `ref` = `AMB-D-n`) — read these
    /// first. Each carries the successor that overturned it, if any, so the GUI can surface a decision
    /// standing on a rotten premise.
    pub builds_on: Vec<DecisionCardPremise>,
    /// The live decisions that stand on this one (reverse edges; `ref` = `AMB-D-n`) — its impact radius:
    /// what a supersede of this decision puts up for review.
    pub built_on_by: Vec<DecisionCardRef>,
    /// The decider — an opaque token, not an entity key, so it is a plain [`crate::view::Ref`] and not a
    /// [`DecisionCardRef`]. `None` when none was recorded.
    pub decided_by: Option<crate::view::Ref>,
    /// Live links to live tasks, in link-`id` order (`ref` = `AMB-T-n`), each with its status.
    pub linked_tasks: Vec<LinkedTaskCardRef>,
}

/// One task a decision produced, on a GUI decision card: the `AMB-T-n` reference plus the task's status, so
/// the card says whether the work it generated is still open.
pub struct LinkedTaskCardRef {
    pub task: DecisionCardRef,
    pub status: String,
}

/// Hydrate one GUI decision card from the read-model (see [`DecisionCardRow`]); `None` when no row
/// carries this id. The one-id case of [`decision_card_rows`].
pub fn decision_card_row(conn: &Connection, decision_id: i64) -> Result<Option<DecisionCardRow>> {
    Ok(decision_card_rows(conn, &[decision_id])?.remove(&decision_id))
}

/// Hydrate a set of GUI decision cards from the read-model (see [`DecisionCardRow`]), keyed by decision
/// id; an id no row carries has no entry. Each part of a card is one query over the whole set, so
/// a page of cards costs a fixed handful of queries however many cards it holds. Any number of ids may be
/// given.
pub fn decision_card_rows(conn: &Connection, decision_ids: &[i64]) -> Result<HashMap<i64, DecisionCardRow>> {
    let started = std::time::Instant::now();
    // One row pulls the decision plus its project (live-only) and decider (any liveness).
    const D: col::decision::Cols = col::decision::of("d");
    const P: col::project::Cols = col::project::of("p");
    let mut sel = Select::new();
    let (id, title, body, status) = (sel.col(D.id), sel.col(D.title), sel.col(D.body), sel.col(D.status));
    let draft = sel.col(D.draft);
    let (decided_at, created_at) = (sel.col(D.decided_at), sel.col(D.created_at));
    let updated_at = sel.col(D.updated_at);
    let pid = sel.col(D.project_id);
    // `NOT NULL` in the registry, `NULL` through this `LEFT JOIN` when the project is gone — see
    // `decision_list`.
    let pname = sel.col(P.name.nullable());
    // `decided_by` is TEXT (a name string, not an fk), read into both fields.
    let decided_by = sel.col(D.decided_by);
    let mut sql = Sql::from(&sel, D.table);
    sql.left_join(P.table, same(P.id, D.project_id)).push_where(Some(&among(D.id, decision_ids)));
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let mut rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            let project_id = pid.get(r)?;
            let project_name = pname.get(r)?;
            let decided_by_id = decided_by.get(r)?;
            let decided_by_name = decided_by.get(r)?;
            let row = DecisionCardRow {
                id: id.get(r)?,
                title: title.get(r)?,
                body: body.get(r)?,
                status: status.get(r)?,
                draft: draft.get(r)?,
                decided_at: decided_at.get(r)?,
                created_at: created_at.get(r)?,
                updated_at: updated_at.get(r)?,
                // Project: present only when live.
                project: project_name.map(|name| ProjectRef { id: project_id, name }),
                // The edge sets are filled below.
                supersedes: Vec::new(),
                superseded_by: Vec::new(),
                amends: Vec::new(),
                amended_by: Vec::new(),
                builds_on: Vec::new(),
                built_on_by: Vec::new(),
                // Decider: an opaque TEXT token read into both id and name, so the name is present
                // whenever the id is — the `unwrap_or_default` never fires. No display placeholder.
                decided_by: decided_by_id
                    .map(|id| crate::view::Ref { id, name: decided_by_name.unwrap_or_default() }),
                linked_tasks: Vec::new(),
            };
            Ok((row.id, row))
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<HashMap<i64, DecisionCardRow>>>()
        .map_err(StoreEngineError::from)?;
    if rows.is_empty() {
        return Ok(rows);
    }
    // Only the ids a row came back for: the parts below need not be asked about ids that are not there.
    let found: Vec<i64> = rows.keys().copied().collect();

    // Live links → live tasks, in link-`id` order, each with its `#n` ref (mirrors
    // `tasks_for_decision` + `view::display_ref`).
    {
        const L: col::decision_task_link::Cols = col::decision_task_link::of("l");
        const T: col::task::Cols = col::task::of("t");
        let mut sel = Select::new();
        let holder = sel.col(L.decision_id);
        let (tid, ttitle, tstatus) = (sel.col(T.id), sel.col(T.title), sel.col(T.status));
        let mut sql = Sql::from(&sel, L.table);
        sql.join(T.table, same(T.id, L.task_id))
            .push_where(Some(&among(L.decision_id, &found)))
            .order_by([Sort::by(L.id)]);
        let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
        let mut links = stmt.query(rusqlite::params_from_iter(sql.params())).map_err(StoreEngineError::from)?;
        while let Some(r) = links.next().map_err(StoreEngineError::from)? {
            let decision_id: i64 = holder.get(r)?;
            let Some(row) = rows.get_mut(&decision_id) else { continue };
            let id = tid.get(r)?;
            row.linked_tasks.push(LinkedTaskCardRef {
                // Live task (`T.title` off the join), so the title is always there.
                task: DecisionCardRef { id, name: Some(ttitle.get(r)?), display_ref: Some(crate::idref::task(id)) },
                status: tstatus.get(r)?,
            });
        }
    }

    // The edges, both directions. A forward target is resolved for any liveness and leaves `name` as
    // `None` when it dangles (the face composes the placeholder); a reverse edge is live-only, so its
    // title is always there (wrapped in `Some`). The id *is* the number, so the `D-n` ref is the id.
    let forward = |(id, title): (i64, Option<String>)| DecisionCardRef {
        display_ref: Some(crate::idref::decision(id)),
        name: title,
        id,
    };
    let reverse = |(id, title): (i64, String)| DecisionCardRef {
        display_ref: Some(crate::idref::decision(id)),
        name: Some(title),
        id,
    };
    for (decision_id, edges) in edges_of_decisions(conn, &found)? {
        let Some(row) = rows.get_mut(&decision_id) else { continue };
        row.supersedes = edges.supersedes.into_iter().map(forward).collect();
        row.superseded_by = edges.superseded_by.into_iter().map(reverse).collect();
        row.amends = edges.amends.into_iter().map(forward).collect();
        row.amended_by = edges.amended_by.into_iter().map(reverse).collect();
        // A premise is a forward target that carries what replaced it: the successor is rendered as a
        // `D-n` ref so the card can say *which* decision overturned the ground it stands on.
        row.builds_on = edges
            .builds_on
            .into_iter()
            .map(|p| DecisionCardPremise {
                decision: forward((p.id, p.title)),
                superseded_by: p.superseded_by.map(crate::idref::decision),
            })
            .collect();
        row.built_on_by = edges.built_on_by.into_iter().map(reverse).collect();
    }
    crate::perf::record_query("engine.decision_card_rows", decision_ids.len(), rows.len(), started.elapsed());
    Ok(rows)
}

/// One dimension value of a project overview (in `order_key` order). `start_on`/`end_on` are the
/// period of a `role: time_axis` value — carried for every value, meaningful only on a time_axis axis.
/// `slug` is the readable key the value answers to outside Amenbo (`AMB-D-735`); it is `None` only for
/// a row still being written, never for one the overview reads back. `closed` is the same shape one
/// role further along: the payload of `role: closable` (`AMB-D-829`), carried for every value and
/// meaningful only where the axis was nominated — a value nothing new is filed under, while everything
/// already filed under it stays.
pub struct DimensionValueRow {
    pub id: i64,
    pub name: String,
    pub slug: Option<String>,
    pub start_on: Option<NaiveDate>,
    pub end_on: Option<NaiveDate>,
    pub closed: bool,
}

/// One dimension (classification axis) of a project overview: id/name/slug/notes plus its live values (in
/// `order_key` order) and the flags the GUI needs to render/operate it. `role` is the snake_case wire
/// text (`none`/`time_axis`), and `cardinality` the same for how many of the axis's values one record
/// may hold (`single`/`multi` — `AMB-D-826`); `ordered` says whether its values carry an order;
/// `show_on_card` says whether a task's value on this axis belongs on its card (`AMB-D-651`);
/// `required` says whether it
/// refuses to be left empty (`AMB-D-734`), which is what lets the GUI hold the button that ends a
/// creation instead of letting the write fail at the door.
pub struct DimensionRow {
    pub id: i64,
    pub name: String,
    /// The readable key the axis answers to outside Amenbo (`AMB-D-735`) — `None` only for a row still
    /// being written, never for one the overview reads back.
    pub slug: Option<String>,
    pub notes: String,
    /// How many of the axis's values one record may hold, as stored (`single`/`multi` — `AMB-D-826`).
    /// It passes straight through to the DTO, the way `role` does: the board reads it to keep an axis
    /// that admits several out of the choices its columns can be split by.
    pub cardinality: String,
    pub role: String,
    pub ordered: bool,
    pub show_on_card: bool,
    pub required: bool,
    /// Which of the two entities the axis classifies, as stored (`task`/`decision`/`both` —
    /// `AMB-D-789`). It passes straight through to the DTO, the way `role` does, because what the
    /// screens do with it is decide which of them offer the axis at all.
    pub applies_to: String,
    /// Whether a task on the axis waits for the values ordered before its own (`AMB-D-990`). The
    /// classification panel reads it to draw the switch that raises it.
    pub sequential: bool,
    pub values: Vec<DimensionValueRow>,
}

/// One project in the snapshot overview, read from the read-model. Carries only what the snapshot's
/// `ProjectDto` needs: identity/colour/icon/view and its live dimensions (with values).
pub struct ProjectRow {
    pub id: i64,
    pub name: String,
    pub color: Option<String>,
    /// The display version of the image the project shows for itself, as a `data:image/…` URL, or
    /// `None` where nobody registered one (`AMB-D-839`). The tabs down the edge of the face draw it
    /// where it is there and fall back to the colour and the first character where it is not
    /// (`AMB-D-838`), and they draw every project — so it rides in the overview rather than being
    /// asked for a project at a time. The original it was baked from stays in the blob store and is
    /// read only when a different size is baked.
    pub icon: Option<String>,
    /// `default_view` as stored (`list`/`board`/`calendar`/`timeline`) — passes straight to the DTO.
    pub default_view: String,
    /// not-yet-done task count (todo/in_progress/blocked) — the sidebar's per-project badge.
    pub open_count: usize,
    pub dimensions: Vec<DimensionRow>,
}

/// The store's live, non-archived projects with their dimensions and values — served from the read-model
/// in a handful of grouped queries. Projects and their dimensions/values are ordered by `order_key`. A
/// closed `reach` sees one project, its own; everything downstream (counts, dimensions) is keyed off the
/// rows this first query returns, so narrowing here narrows the whole overview.
pub fn project_overview(conn: &Connection, reach: crate::reach::Reach) -> Result<Vec<ProjectRow>> {
    let reach = reach.project();

    let mut projects = overview_projects(conn, reach)?;
    let mut dimensions_by_project = overview_dimensions(conn, reach)?;
    let mut values_by_dimension = overview_dimension_values(conn, reach)?;
    let mut open_count_by_project = overview_open_counts(conn, reach)?;

    for proj in &mut projects {
        let mut dimensions = dimensions_by_project.remove(&proj.id).unwrap_or_default();
        for dim in &mut dimensions {
            dim.values = values_by_dimension.remove(&dim.id).unwrap_or_default();
        }
        proj.dimensions = dimensions;
        proj.open_count = open_count_by_project.remove(&proj.id).unwrap_or(0);
    }

    Ok(projects)
}

/// The reach narrows each of the overview's queries through the column that query reaches the project by
/// — the scope and its value travel together, rather than as a fragment each caller had to count `?1`
/// against. An open reach adds no predicate at all.
fn scoped<N: Nullability>(reach: Option<i64>, c: Col<Int, N>) -> Option<Pred> {
    reach.map(|pid| Pred::eq(c, pid))
}

/// The overview's live (non-archived) projects in `order_key` order, with the counts and dimensions still
/// empty — every other query below is keyed off these rows, so narrowing here narrows the whole overview.
fn overview_projects(conn: &Connection, reach: Option<i64>) -> Result<Vec<ProjectRow>> {
    const P: col::project::Cols = col::project::ALL;

    let mut sel = Select::new();
    let (id, name, color, icon, default_view) =
        (sel.col(P.id), sel.col(P.name), sel.col(P.color), sel.col(P.icon), sel.col(P.default_view));
    let pred = Pred::all([not_archived(P)].into_iter().chain(scoped(reach, P.id)));
    let mut sql = Sql::from(&sel, P.table);
    sql.push_where(pred.as_ref())
        .order_by([Sort::by(P.order_key), Sort::by(P.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok(ProjectRow {
                id: id.get(r)?,
                name: name.get(r)?,
                color: color.get(r)?,
                icon: icon.get(r)?,
                default_view: default_view.get(r)?,
                open_count: 0,
                dimensions: Vec::new(),
            })
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<ProjectRow>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// The dimensions of those projects, grouped by project in `order_key` order — their values are read by
/// [`overview_dimension_values`], the second half of the same grouped pass.
fn overview_dimensions(
    conn: &Connection,
    reach: Option<i64>,
) -> Result<HashMap<i64, Vec<DimensionRow>>> {
    const P: col::project::Cols = col::project::ALL;
    const D: col::dimension::Cols = col::dimension::of("d");

    let mut sel = Select::new();
    let (project_id, id, name) = (sel.col(D.project_id), sel.col(D.id), sel.col(D.name));
    let (notes, role, ordered) = (sel.col(D.notes), sel.col(D.role), sel.col(D.ordered));
    let cardinality = sel.col(D.cardinality);
    let (show_on_card, required, slug) = (sel.col(D.show_on_card), sel.col(D.required), sel.col(D.slug));
    let (applies_to, sequential) = (sel.col(D.applies_to), sel.col(D.sequential));
    // The project is joined to keep a dimension whose project is gone out of the overview, not for a
    // column of its own — so it is named here and nowhere else.
    let mut sql = Sql::from(&sel, D.table);
    sql.join(P.table, same(P.id, D.project_id))
        .push_where(scoped(reach, D.project_id).as_ref())
        .order_by([Sort::by(D.order_key), Sort::by(D.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok((
                project_id.get(r)?,
                DimensionRow {
                    id: id.get(r)?,
                    name: name.get(r)?,
                    slug: slug.get(r)?,
                    notes: notes.get(r)?,
                    cardinality: cardinality.get(r)?,
                    role: role.get(r)?,
                    ordered: ordered.get(r)?,
                    show_on_card: show_on_card.get(r)?,
                    required: required.get(r)?,
                    applies_to: applies_to.get(r)?,
                    sequential: sequential.get(r)?,
                    values: Vec::new(),
                },
            ))
        })
        .map_err(StoreEngineError::from)?;
    let mut by_project: HashMap<i64, Vec<DimensionRow>> = HashMap::new();
    for row in rows {
        let (pid, dim) = row.map_err(StoreEngineError::from)?;
        by_project.entry(pid).or_default().push(dim);
    }
    Ok(by_project)
}

/// The live values of those dimensions, grouped by dimension in `order_key` order.
fn overview_dimension_values(
    conn: &Connection,
    reach: Option<i64>,
) -> Result<HashMap<i64, Vec<DimensionValueRow>>> {
    const D: col::dimension::Cols = col::dimension::of("d");
    const V: col::dimension_value::Cols = col::dimension_value::of("v");

    let mut sel = Select::new();
    let (dimension_id, id, name) = (sel.col(V.dimension_id), sel.col(V.id), sel.col(V.name));
    let (slug, start_on, end_on) = (sel.col(V.slug), sel.col(V.start_on), sel.col(V.end_on));
    let closed = sel.col(V.closed);
    let mut sql = Sql::from(&sel, V.table);
    sql.join(D.table, same(D.id, V.dimension_id))
        .push_where(scoped(reach, D.project_id).as_ref())
        .order_by([Sort::by(V.order_key), Sort::by(V.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok((
                dimension_id.get(r)?,
                DimensionValueRow {
                    id: id.get(r)?,
                    name: name.get(r)?,
                    slug: slug.get(r)?,
                    start_on: parse_card_date(start_on.get(r)?)?,
                    end_on: parse_card_date(end_on.get(r)?)?,
                    closed: closed.get(r)?,
                },
            ))
        })
        .map_err(StoreEngineError::from)?;
    let mut by_dimension: HashMap<i64, Vec<DimensionValueRow>> = HashMap::new();
    for row in rows {
        let (did, val) = row.map_err(StoreEngineError::from)?;
        by_dimension.entry(did).or_default().push(val);
    }
    Ok(by_dimension)
}

/// Open (not-yet-done) task count per project, in one grouped pass over live tasks. Placement is
/// task-held (`task.project_id`); "open" = status other than `done`, matching the sidebar smart-view
/// badges.
fn overview_open_counts(conn: &Connection, reach: Option<i64>) -> Result<HashMap<i64, usize>> {
    const TA: col::task::Cols = col::task::ALL;

    let mut sel = Select::new();
    // `project_id` is nullable in the registry, and the `WHERE` below is what makes it present here.
    let project_id = sel.col(TA.project_id.required());
    let count = sel.count_all();
    let pred = Pred::all(
        [still_open(TA.status), Pred::is_not_null(TA.project_id)]
            .into_iter()
            .chain(scoped(reach, TA.project_id)),
    );
    let mut sql = Sql::from(&sel, TA.table);
    sql.push_where(pred.as_ref()).group_by([TA.project_id.to_sql()]);
    grouped_counts(conn, &sql, project_id, count)
}

/// Read a `GROUP BY project_id` count back as a map — the shape the overview's count comes in.
fn grouped_counts(
    conn: &Connection,
    sql: &Sql,
    project_id: Slot<i64>,
    count: Slot<i64>,
) -> Result<HashMap<i64, usize>> {
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok((project_id.get(r)?, count.get(r)? as usize))
        })
        .map_err(StoreEngineError::from)?;
    let mut by_project: HashMap<i64, usize> = HashMap::new();
    for row in rows {
        let (pid, count) = row.map_err(StoreEngineError::from)?;
        by_project.insert(pid, count);
    }
    Ok(by_project)
}

/// A project the store has **not** archived. The flag is a `bool` a row need not carry, so it can read as
/// `NULL`, and absent means not archived — the same reading `COALESCE(archived, 0)` gives, said in
/// predicates instead of in a column expression.
fn not_archived(p: col::project::Cols) -> Pred {
    Pred::is_null(p.archived).or(Pred::eq(p.archived, false))
}

/// Its complement: a project the store has archived. The two partition the projects, which is what keeps
/// the sidebar's active and archived sections from ever both holding one.
fn archived(p: col::project::Cols) -> Pred {
    Pred::eq(p.archived, true)
}

/// The `(dimension_id, value_id)` assignments a single task carries — served from the read-model so the GUI
/// detail pane can reflect a task's current axis values. The one-id case of
/// [`dimension_assignments_of_tasks`].
pub fn task_dimension_assignments(conn: &Connection, task_id: i64) -> Result<Vec<(i64, i64)>> {
    Ok(dimension_assignments_of_tasks(conn, &[task_id])?.remove(&task_id).unwrap_or_default())
}

/// The `(dimension_id, value_id)` assignments each of these tasks carries, by task id — every value it has
/// on every axis (`AMB-D-826`), read for a page of them at once. Live task↔value links to live values only,
/// in `task_dimension_value`-`id` order; a task with none has no entry.
pub fn dimension_assignments_of_tasks(
    conn: &Connection,
    task_ids: &[i64],
) -> Result<HashMap<i64, Vec<(i64, i64)>>> {
    const TV: col::task_dimension_value::Cols = col::task_dimension_value::of("tv");
    const V: col::dimension_value::Cols = col::dimension_value::of("v");
    let mut sel = Select::new();
    let (task, dimension, value) = (sel.col(TV.task_id), sel.col(TV.dimension_id), sel.col(TV.value_id));
    // The value is joined to drop an assignment whose value is gone, not for a column of its own.
    let mut sql = Sql::from(&sel, TV.table);
    sql.join(V.table, same(V.id, TV.value_id))
        .push_where(Some(&among(TV.task_id, task_ids)))
        .order_by([Sort::by(TV.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let mut rows = stmt.query(rusqlite::params_from_iter(sql.params())).map_err(StoreEngineError::from)?;
    let mut out: HashMap<i64, Vec<(i64, i64)>> = HashMap::new();
    while let Some(r) = rows.next().map_err(StoreEngineError::from)? {
        out.entry(task.get(r)?).or_default().push((dimension.get(r)?, value.get(r)?));
    }
    Ok(out)
}

/// What one task is classified as, in words: `(dimension, value)` names, one pair per axis it sits on.
///
/// The same rows [`task_dimension_assignments`] serves by id, resolved here instead — for a face that
/// prints rather than joins. The GUI already holds every axis and value in hand and needs only the ids;
/// a CLI showing one task does not, and asking it to fetch the project's whole classification to name
/// two values would be the join done the long way round.
///
/// Ordered by the **axis**, not by when the assignment was made, so two tasks classified in a different
/// order still read down the same columns. A multi-select axis contributes one pair per value it was
/// answered with (`AMB-D-826`), and those sort by the value — the axis's own order where it has one, so
/// the row of chips reads the way the axis is written rather than the way it was filled in.
pub fn task_classification(conn: &Connection, task_id: i64) -> Result<Vec<(String, String)>> {
    const TV: col::task_dimension_value::Cols = col::task_dimension_value::of("tv");
    const D: col::dimension::Cols = col::dimension::of("d");
    const V: col::dimension_value::Cols = col::dimension_value::of("v");
    let mut sel = Select::new();
    let (dimension, value) = (sel.col(D.name), sel.col(V.name));
    let mut sql = Sql::from(&sel, TV.table);
    // Both joins are inner: an assignment whose axis or value is gone names nothing to print.
    sql.join(D.table, same(D.id, TV.dimension_id))
        .join(V.table, same(V.id, TV.value_id))
        .push_where(Some(&Pred::eq(TV.task_id, task_id)))
        .order_by([Sort::by(D.order_key), Sort::by(D.id), Sort::by(V.order_key), Sort::by(V.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok((dimension.get(r)?, value.get(r)?))
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<(String, String)>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// The decisions the `dim:` / `time_axis:` tokens select, read whole in one query — the shape `task:`
/// and the words already take on this side (`decision list` matches in Rust over a page it has already
/// read, so what it wants is a set to test membership against, not a predicate). Every token must hold,
/// so the per-axis predicates AND. An empty `filters` selects every decision, which is the caller's cue
/// not to ask at all.
pub fn decisions_matching_dimensions(
    conn: &Connection,
    filters: &[crate::query::DimensionFilter],
) -> Result<Vec<i64>> {
    let pred = dimension_preds(filters, DECISION_AXIS_LINK, DEC.id).into_iter().reduce(Pred::and);
    select_ids(conn, DEC.id, pred.as_ref())
}

/// The `(dimension_id, value_id)` assignments a single **decision** carries — [`task_dimension_assignments`]'s
/// twin (`AMB-D-781`), for the pane that reflects a decision's current axis values. The one-id case of
/// [`dimension_assignments_of_decisions`].
pub fn decision_dimension_assignments(conn: &Connection, decision_id: i64) -> Result<Vec<(i64, i64)>> {
    Ok(dimension_assignments_of_decisions(conn, &[decision_id])?.remove(&decision_id).unwrap_or_default())
}

/// The `(dimension_id, value_id)` assignments each of these decisions carries, by decision id — every value
/// it has on every axis (`AMB-D-826`), read for a page of them at once. Live decision↔value links to live
/// values only, in `decision_dimension_value`-`id` order; a decision with none has no entry.
pub fn dimension_assignments_of_decisions(
    conn: &Connection,
    decision_ids: &[i64],
) -> Result<HashMap<i64, Vec<(i64, i64)>>> {
    const DV: col::decision_dimension_value::Cols = col::decision_dimension_value::of("dv");
    const V: col::dimension_value::Cols = col::dimension_value::of("v");
    let mut sel = Select::new();
    let (decision, dimension, value) = (sel.col(DV.decision_id), sel.col(DV.dimension_id), sel.col(DV.value_id));
    // The value is joined to drop an assignment whose value is gone, not for a column of its own.
    let mut sql = Sql::from(&sel, DV.table);
    sql.join(V.table, same(V.id, DV.value_id))
        .push_where(Some(&among(DV.decision_id, decision_ids)))
        .order_by([Sort::by(DV.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let mut rows = stmt.query(rusqlite::params_from_iter(sql.params())).map_err(StoreEngineError::from)?;
    let mut out: HashMap<i64, Vec<(i64, i64)>> = HashMap::new();
    while let Some(r) = rows.next().map_err(StoreEngineError::from)? {
        out.entry(decision.get(r)?).or_default().push((dimension.get(r)?, value.get(r)?));
    }
    Ok(out)
}

/// What one decision is classified as, in words — [`task_classification`]'s twin, ordered by the **axis**
/// and then by the value for the same reasons, and read by the face that prints a decision rather than
/// joins.
pub fn decision_classification(conn: &Connection, decision_id: i64) -> Result<Vec<(String, String)>> {
    const DV: col::decision_dimension_value::Cols = col::decision_dimension_value::of("dv");
    const D: col::dimension::Cols = col::dimension::of("d");
    const V: col::dimension_value::Cols = col::dimension_value::of("v");
    let mut sel = Select::new();
    let (dimension, value) = (sel.col(D.name), sel.col(V.name));
    let mut sql = Sql::from(&sel, DV.table);
    // Both joins are inner: an assignment whose axis or value is gone names nothing to print.
    sql.join(D.table, same(D.id, DV.dimension_id))
        .join(V.table, same(V.id, DV.value_id))
        .push_where(Some(&Pred::eq(DV.decision_id, decision_id)))
        .order_by([Sort::by(D.order_key), Sort::by(D.id), Sort::by(V.order_key), Sort::by(V.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok((dimension.get(r)?, value.get(r)?))
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<(String, String)>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// The `(task_id, value_id)` assignments for one dimension across a project, every one of them, for the
/// edits to an axis that have to look at all its tasks (`ops::dimension`). A surface drawing cards reads
/// [`TaskCardRow::dimension_values`] instead, which comes with the page. Live links to live values only,
/// scoped to live tasks of the project.
pub fn project_dimension_assignments(
    conn: &Connection,
    project_id: i64,
    dimension_id: i64,
) -> Result<Vec<(i64, i64)>> {
    const TV: col::task_dimension_value::Cols = col::task_dimension_value::of("tv");
    const T: col::task::Cols = col::task::of("t");
    let mut sel = Select::new();
    const V: col::dimension_value::Cols = col::dimension_value::of("v");
    let (task, value) = (sel.col(TV.task_id), sel.col(TV.value_id));
    let mut sql = Sql::from(&sel, TV.table);
    sql.join(T.table, same(T.id, TV.task_id))
        .join(V.table, same(V.id, TV.value_id))
        .push_where(Some(
            &Pred::eq(TV.dimension_id, dimension_id).and(Pred::eq(T.project_id, project_id)),
        ))
        .order_by([Sort::by(TV.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| Ok((task.get(r)?, value.get(r)?)))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<(i64, i64)>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// How many of a project's tasks answer one dimension with one value — the rows
/// [`project_dimension_assignments`] would give for it, counted instead of read out. Which entity the axis
/// classifies is not asked: an axis narrowed off tasks keeps the assignments it had (`AMB-D-789`), and
/// those still hold a required axis's value against removal.
pub fn dimension_value_task_count(
    conn: &Connection,
    project_id: i64,
    dimension_id: i64,
    value_id: i64,
) -> Result<usize> {
    const TV: col::task_dimension_value::Cols = col::task_dimension_value::of("tv");
    const T: col::task::Cols = col::task::of("t");
    const V: col::dimension_value::Cols = col::dimension_value::of("v");
    let started = std::time::Instant::now();
    let mut sel = Select::new();
    let count = sel.count_all();
    let mut sql = Sql::from(&sel, TV.table);
    sql.join(T.table, same(T.id, TV.task_id))
        .join(V.table, same(V.id, TV.value_id))
        .push_where(Some(
            &Pred::eq(TV.dimension_id, dimension_id)
                .and(Pred::eq(TV.value_id, value_id))
                .and(Pred::eq(T.project_id, project_id)),
        ));
    let count = conn
        .query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| count.get(r))
        .map_err(StoreEngineError::from)?;
    crate::perf::record_count_query("engine.dimension_value_task_count", count.max(0) as usize, started.elapsed());
    Ok(count.max(0) as usize)
}

/// The `(decision_id, value_id)` assignments for one dimension across a project — [`project_dimension_assignments`]'s
/// twin on the decision side (`AMB-D-781`). Live links to live values only, scoped to the project's
/// decisions.
pub fn project_decision_dimension_assignments(
    conn: &Connection,
    project_id: i64,
    dimension_id: i64,
) -> Result<Vec<(i64, i64)>> {
    const DV: col::decision_dimension_value::Cols = col::decision_dimension_value::of("dv");
    const D: col::decision::Cols = col::decision::of("d");
    const V: col::dimension_value::Cols = col::dimension_value::of("v");
    let mut sel = Select::new();
    let (decision, value) = (sel.col(DV.decision_id), sel.col(DV.value_id));
    let mut sql = Sql::from(&sel, DV.table);
    sql.join(D.table, same(D.id, DV.decision_id))
        .join(V.table, same(V.id, DV.value_id))
        .push_where(Some(
            &Pred::eq(DV.dimension_id, dimension_id).and(Pred::eq(D.project_id, project_id)),
        ))
        .order_by([Sort::by(DV.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok((decision.get(r)?, value.get(r)?))
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<(i64, i64)>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// The live name of a project, or `None` if it does not exist / is deleted. Lets read paths surface a
/// not-found error without hydrating the whole `project` Vec.
pub fn project_name(conn: &Connection, project_id: i64) -> Result<Option<String>> {
    const P: col::project::Cols = col::project::ALL;
    scalar_by_id(conn, P.id, P.name, project_id)
}

/// The editable fields of a single project (name/notes/colour/icon/view/archived) — served from the
/// read-model so the GUI settings screen can prefill its form without hydrating the whole `project` Vec.
/// Includes archived projects (the settings screen is the unarchive path); excludes only the deleted.
/// `None` when the project is absent/deleted.
pub struct ProjectSettingsRow {
    pub id: i64,
    pub name: String,
    pub notes: String,
    pub color: Option<String>,
    /// The display version of the project's icon, as a `data:image/…` URL (`AMB-D-839`) — what the screen
    /// shows beside the choose/clear buttons. The original's hash is not here: the screen never sends it
    /// back, and re-registering replaces both halves at once.
    pub icon: Option<String>,
    pub default_view: String,
    pub archived: bool,
}

pub fn project_settings(conn: &Connection, project_id: i64) -> Result<Option<ProjectSettingsRow>> {
    const P: col::project::Cols = col::project::ALL;
    let mut sel = Select::new();
    let (id, name, notes) = (sel.col(P.id), sel.col(P.name), sel.col(P.notes));
    let (color, icon) = (sel.col(P.color), sel.col(P.icon));
    let default_view = sel.col(P.default_view);
    // `COALESCE`d: a row that carries no value for the column reads as NULL.
    let archived = sel.expr::<bool>(format!("COALESCE({}, 0)", P.archived.to_sql()));
    let mut sql = Sql::from(&sel, P.table);
    sql.push_where(Some(&Pred::eq(P.id, project_id)));
    conn.query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| {
        Ok(ProjectSettingsRow {
            id: id.get(r)?,
            name: name.get(r)?,
            notes: notes.get(r)?,
            color: color.get(r)?,
            icon: icon.get(r)?,
            default_view: default_view.get(r)?,
            archived: archived.get(r)?,
        })
    })
    .optional()
    .map_err(StoreEngineError::from)
}

/// A single archived project for the GUI's "Archived (N)" sidebar section — minimal fields, no
/// dimensions. [`project_overview`] deliberately excludes archived projects to keep the active sidebar
/// clean; this is the separate read path that supplies them for listing + restore.
pub struct ArchivedProjectRow {
    pub id: i64,
    pub name: String,
    pub color: Option<String>,
    /// Last-write timestamp (roughly "when archived") — the section orders on it, newest first.
    pub updated_at: String,
}

/// The store's archived (but not deleted) projects for the sidebar's "Archived" section, served from the
/// read-model. The complement of [`project_overview`]'s `archived = 0` filter, so the two paths partition
/// the live projects and never both surface the same one. Ordered newest-updated first with a stable `id`
/// tiebreak.
pub fn archived_projects(conn: &Connection) -> Result<Vec<ArchivedProjectRow>> {
    const P: col::project::Cols = col::project::ALL;
    let mut sel = Select::new();
    let (id, name, color) = (sel.col(P.id), sel.col(P.name), sel.col(P.color));
    // `COALESCE`d: a row that carries no value for the column reads as NULL.
    let updated_at = sel.expr::<String>(format!("COALESCE({}, '')", P.updated_at.to_sql()));
    let mut sql = Sql::from(&sel, P.table);
    sql.push_where(Some(&archived(P)))
        .order_by([Sort::by(P.updated_at).desc(), Sort::by(P.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok(ArchivedProjectRow {
                id: id.get(r)?,
                name: name.get(r)?,
                color: color.get(r)?,
                updated_at: updated_at.get(r)?,
            })
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<ArchivedProjectRow>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

// ───────────────────────── card hydration ─────────────────────────

/// Box a parse failure into the `rusqlite` conversion error (mirrors `hydrate::bad`), so a bad
/// enum/date in the read-model surfaces as a normal read error rather than a panic.
fn card_bad(msg: String) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, msg.into())
}

/// A nullable `%Y-%m-%d` day, parsed from the value a [`Select`] slot read (same vocabulary as
/// `hydrate::date_opt`) — the column has been named once, by the projection, so there is no second name
/// to spell here.
fn parse_card_date(stored: Option<String>) -> rusqlite::Result<Option<NaiveDate>> {
    match stored {
        Some(s) => NaiveDate::parse_from_str(&s, "%Y-%m-%d")
            .map(Some)
            .map_err(|e| card_bad(format!("bad date {s:?}: {e}"))),
        None => Ok(None),
    }
}

/// A day-or-instant pair (`AMB-D-1082`), parsed from the two values a [`Select`] slot pair read — the
/// card path's `hydrate::schedule`.
fn parse_card_schedule(
    on: Option<String>,
    at: Option<String>,
) -> rusqlite::Result<Option<crate::model::Schedule>> {
    let at = match at {
        Some(s) => Some(
            crate::time::Timestamp::parse_rfc3339(&s)
                .ok_or_else(|| card_bad(format!("bad instant {s:?}")))?,
        ),
        None => None,
    };
    Ok(crate::model::Schedule::from_columns(parse_card_date(on)?, at))
}

/// A required enum-as-text value, parsed through the model's `parse` (the same vocabulary the forward
/// projection writes), so the card path cannot drift from what was written. The column comes along
/// to name itself in the error — it is the identifier the projection already carries, not a second
/// spelling of the column.
fn card_enum_req<T, N: Nullability>(
    col: Col<SqlText, N>,
    stored: String,
    f: impl Fn(&str) -> Option<T>,
) -> rusqlite::Result<T> {
    f(&stored).ok_or_else(|| card_bad(format!("unknown {} value {stored:?}", col.name())))
}

/// The same, for a nullable enum-as-text column: absent stays absent, present must parse.
fn card_enum_opt<T, N: Nullability>(
    col: Col<SqlText, N>,
    stored: Option<String>,
    f: impl Fn(&str) -> Option<T>,
) -> rusqlite::Result<Option<T>> {
    match stored {
        Some(s) => card_enum_req(col, s, f).map(Some),
        None => Ok(None),
    }
}

/// Task base fields a [`TaskCompact`] card needs from the `task` table (everything not resolved by
/// a join: placement context, assignee name and open-blocker derivation are filled separately).
struct CardBase {
    id: i64,
    title: String,
    status: TaskStatus,
    due: Option<crate::model::Schedule>,
    start: Option<crate::model::Schedule>,
    priority: Option<Priority>,
    assignee_kind: Option<ActorKind>,
    draft: bool,
}

/// The placement context of a task: the project ref resolved from its placement,
/// `None` when there is no such referent.
struct PrimaryCtx {
    project: Option<ProjectRef>,
}

/// Hydrate a set of task ids into [`TaskCompact`] cards **directly from the SQL read-model**: rather
/// than indexing every record, it joins only the page's tasks to their placement / assignee /
/// open blockers. Cards come back in the input order; an id with no *live* task is skipped. A card takes
/// the project it is placed in as its project, gates the project name on liveness, and carries the
/// live blockers that have not ended, in dependency-`id` order. The ids come from somewhere — a query, a feed, a
/// caller's own list — so the reach is declared here too: under a closed one, an id outside the bound
/// project hydrates no card, exactly as a non-live id does. Hydration is the last step before content
/// reaches a face, so this is the floor that holds even when the ids arrived without passing a scoped
/// query.
pub fn hydrate_task_cards(
    conn: &Connection,
    reach: crate::reach::Reach,
    ids: &[i64],
    today: NaiveDate,
    now: crate::time::Timestamp,
) -> Result<Vec<TaskCompact>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }

    // 1) Base task rows (live only, in reach only). The reach rides on the id set as one predicate, so
    //    the scope cannot be appended without its value.
    const TA: col::task::Cols = col::task::ALL;
    let mut base_by_id: HashMap<i64, CardBase> = HashMap::new();
    {
        let mut sel = Select::new();
        let (id, title, status) = (sel.col(TA.id), sel.col(TA.title), sel.col(TA.status));
        let (due_on, start_on) = (sel.col(TA.due_on), sel.col(TA.start_on));
        let (due_at, start_at) = (sel.col(TA.due_at), sel.col(TA.start_at));
        let (priority, assignee_kind) = (sel.col(TA.priority), sel.col(TA.assignee_kind));
        let draft = sel.col(TA.draft);
        let mut pred = Pred::is_in(TA.id, ids.iter().copied());
        if let Some(pid) = reach.project() {
            pred = pred.and(Pred::eq(TA.project_id, pid));
        }
        let mut sql = Sql::from(&sel, TA.table);
        sql.push_where(Some(&pred));
        let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(sql.params()), |r| {
                Ok(CardBase {
                    id: id.get(r)?,
                    title: title.get(r)?,
                    status: card_enum_req(TA.status, status.get(r)?, TaskStatus::parse)?,
                    due: parse_card_schedule(due_on.get(r)?, due_at.get(r)?)?,
                    start: parse_card_schedule(start_on.get(r)?, start_at.get(r)?)?,
                    priority: card_enum_opt(TA.priority, priority.get(r)?, Priority::parse)?,
                    assignee_kind: card_enum_opt(
                        TA.assignee_kind,
                        assignee_kind.get(r)?,
                        ActorKind::parse,
                    )?,
                    draft: draft.get(r)?,
                })
            })
            .map_err(StoreEngineError::from)?;
        for row in rows {
            let b = row.map_err(StoreEngineError::from)?;
            base_by_id.insert(b.id, b);
        }
    }

    // The ids that hydrated a base row — an id that is not live, or (under a closed reach) not in the
    // bound project, is gone. The joins below key off these, so nothing more of an out-of-reach task is
    // read at all.
    let hydrated: Vec<i64> = ids.iter().copied().filter(|id| base_by_id.contains_key(id)).collect();
    if hydrated.is_empty() {
        return Ok(Vec::new());
    }

    // 2) Placement (task-held) + project name. The LEFT JOIN gates the ref on the referent being live,
    //    exactly as the per-id `placement_of` does.
    let mut ctx_by_task: HashMap<i64, PrimaryCtx> = HashMap::new();
    {
        const T: col::task::Cols = col::task::of("t");
        const P: col::project::Cols = col::project::of("p");
        let mut sel = Select::new();
        let task = sel.col(T.id);
        // Present by the WHERE, and absent through the LEFT JOIN when the project is gone — neither
        // optionality is the column's own (see `placement_of`).
        let project_id = sel.col(T.project_id.required());
        let pname = sel.col(P.name.nullable());
        let pred =
            Pred::is_in(T.id, hydrated.iter().copied()).and(Pred::is_not_null(T.project_id));
        let mut sql = Sql::from(&sel, T.table);
        sql.left_join(P.table, same(P.id, T.project_id)).push_where(Some(&pred));
        let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
        let mut rows =
            stmt.query(rusqlite::params_from_iter(sql.params())).map_err(StoreEngineError::from)?;
        while let Some(r) = rows.next().map_err(StoreEngineError::from)? {
            let task_id = task.get(r)?;
            if ctx_by_task.contains_key(&task_id) {
                continue;
            }
            let project = match pname.get(r)? {
                Some(name) => Some(ProjectRef { id: project_id.get(r)?, name }),
                None => None,
            };
            ctx_by_task.insert(task_id, PrimaryCtx { project });
        }
    }

    // 3) Open blockers: live dependency → a blocker that has not ended, in dependency-id order (the same
    //    `still_open` predicate the `ready:` filter and `open_blockers` apply).
    let mut blocked_by_task: HashMap<i64, Vec<i64>> = HashMap::new();
    {
        const D: col::task_dependency::Cols = col::task_dependency::of("d");
        const B: col::task::Cols = col::task::of("b");
        let mut sel = Select::new();
        let (task, blocker) = (sel.col(D.task_id), sel.col(D.blocked_by_id));
        let pred =
            Pred::is_in(D.task_id, hydrated.iter().copied()).and(still_open(B.status));
        let mut sql = Sql::from(&sel, D.table);
        sql.join(B.table, same(B.id, D.blocked_by_id))
            .push_where(Some(&pred))
            .order_by([Sort::by(D.task_id), Sort::by(D.id)]);
        let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
        let mut rows =
            stmt.query(rusqlite::params_from_iter(sql.params())).map_err(StoreEngineError::from)?;
        while let Some(r) = rows.next().map_err(StoreEngineError::from)? {
            blocked_by_task.entry(task.get(r)?).or_default().push(blocker.get(r)?);
        }
    }

    // 4) Unsettled premises: decision link → `unsettled_premise` decision, in link-id order (mirrors
    //    `view::blocked_by_decisions` / the `ready:` filter, which share the same predicate).
    let mut blocked_by_decision: HashMap<i64, Vec<i64>> = HashMap::new();
    {
        const L: col::decision_task_link::Cols = col::decision_task_link::of("l");
        let mut sel = Select::new();
        let (task, decision) = (sel.col(L.task_id), sel.col(L.decision_id));
        const DC: col::decision::Cols = col::decision::of("dc");
        let pred =
            Pred::is_in(L.task_id, hydrated.iter().copied()).and(unsettled_premise(DC));
        let mut sql = Sql::from(&sel, L.table);
        sql.join(DC.table, same(DC.id, L.decision_id))
            .push_where(Some(&pred))
            .order_by([Sort::by(L.task_id), Sort::by(L.id)]);
        let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
        let mut rows =
            stmt.query(rusqlite::params_from_iter(sql.params())).map_err(StoreEngineError::from)?;
        while let Some(r) = rows.next().map_err(StoreEngineError::from)? {
            blocked_by_decision.entry(task.get(r)?).or_default().push(decision.get(r)?);
        }
    }

    // 5) Values waited on: the fifth premise's reasons (`AMB-D-990`), read the way the filter asks it.
    let mut waiting_by_task = waiting_on_values(conn, hydrated.iter().copied())?;

    // Assemble cards in input-id order; skip ids with no live task (parity with list).
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let Some(b) = base_by_id.get(id) else { continue };
        let ctx = ctx_by_task.get(id);
        let blocked_by_open = blocked_by_task.get(id).cloned().unwrap_or_default();
        let blocked_by_decisions = blocked_by_decision.get(id).cloned().unwrap_or_default();
        let waiting_on_values = waiting_by_task.remove(id).unwrap_or_default();
        let ready = crate::view::is_ready(
            !blocked_by_open.is_empty(),
            !blocked_by_decisions.is_empty(),
            b.start,
            today,
            now,
            b.draft,
            !waiting_on_values.is_empty(),
        );
        let not_started_until = crate::view::not_started_until(b.start, today, now);
        out.push(TaskCompact {
            id: b.id,
            title: b.title.clone(),
            completed: b.status == TaskStatus::Done,
            status: b.status,
            due: b.due,
            start: b.start,
            priority: b.priority,
            draft: b.draft,
            r#ref: crate::idref::task(b.id),
            project: ctx.and_then(|c| c.project.clone()),
            assignee_kind: b.assignee_kind,
            blocked_by_open,
            blocked_by_decisions,
            not_started_until,
            waiting_on_values,
            ready,
        });
    }
    Ok(out)
}

/// The `status` view's four task buckets as ordered id lists, plus the three summary counts that are
/// not a bucket length (the other three counts equal `overdue`/`due_today`/`in_progress` lengths).
/// Fed to [`hydrate_task_cards`] so `status` serves O(result) cards from SQL — the id-list counterpart
/// of `query`'s `StatusBuckets`.
///
/// A deadline is `due_on` or `due_at` (`AMB-D-1082`), and the day buckets read both the way `due:` does
/// ([`due_pred`]): an instant falls on the reader's day, and is overdue the moment `now` passes it.
pub struct StatusBucketIds {
    /// `due:overdue` — most-overdue first ([`due_order`]), then priority, then id — matching
    /// `query::status`.
    pub overdue: Vec<i64>,
    /// `due:today`, ordered by priority then id.
    pub due_today: Vec<i64>,
    /// `due:week` (includes today), ordered by [`due_order`] then id.
    pub due_week: Vec<i64>,
    /// Reserved — `status == in_progress` — in id order. The only bucket read off the status field
    /// rather than off a day: what someone has their hands on is what they declared, not what the
    /// calendar implies.
    pub in_progress: Vec<i64>,
    /// Not done and due within the seven days after today (excludes today; distinct from `due_week`).
    pub upcoming_7d: usize,
    /// Not done with no deadline, neither a day nor an instant.
    pub no_due: usize,
    /// Done with `completed_at` on `today` (UTC, matching `Timestamp`'s storage).
    pub completed_today: usize,
}

/// Compute the [`StatusBucketIds`] from the read-model. Every bucket tiebreaks on `id`. Each column
/// compares lexicographically against its own shape — `due_on` as `YYYY-MM-DD`, `due_at` and
/// `completed_at` as fixed-width UTC RFC3339 — so string comparison is chronological.
/// `reach` scopes every bucket and every count (an AI reaches only the project its `.amenbo` names, so
/// its `status` must not count every project); [`crate::reach::Reach::All`] counts everything, which is
/// what a human gets.
pub fn status_bucket_ids(
    conn: &Connection,
    today: NaiveDate,
    now: crate::time::Timestamp,
    reach: crate::reach::Reach,
) -> Result<StatusBucketIds> {
    let project_id = reach.project();
    let today_s = today.to_string();
    let week_end = today + Duration::days(7);

    // Every bucket asks its question of the tasks in reach, so the scope is `AND`-ed onto the bucket's
    // own predicate — carrying its bind with it, rather than being appended as a fragment whose `?N` each
    // caller had to count off against its own params.
    let scoped = |p: Pred| match project_id {
        Some(pid) => p.and(Pred::eq(T.project_id, pid)),
        None => p,
    };
    let open = || still_open(T.status);
    // The day buckets are the `due:` filter's own arms, so the two cannot come to disagree about which
    // deadline is overdue, due today, or not written.
    let due = |f: DueFilter| open().and(due_pred(&f, today, now));

    let collect = |pred: Pred, order: Vec<Sort>| -> Result<Vec<i64>> {
        let mut sel = Select::new();
        let id = sel.col(T.id);
        let mut sql = Sql::from(&sel, T.table);
        sql.push_where(Some(&scoped(pred))).order_by(order);
        let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
        let ids = stmt
            .query_map(rusqlite::params_from_iter(sql.params()), |r| id.get(r))
            .map_err(StoreEngineError::from)?
            .collect::<rusqlite::Result<Vec<i64>>>()
            .map_err(StoreEngineError::from)?;
        Ok(ids)
    };
    let count = |pred: Pred| -> Result<usize> {
        let mut sel = Select::new();
        let matched = sel.count_all();
        let mut sql = Sql::from(&sel, T.table);
        sql.push_where(Some(&scoped(pred)));
        let n: i64 = conn
            .query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| matched.get(r))
            .map_err(StoreEngineError::from)?;
        Ok(n as usize)
    };

    // Every bucket tiebreaks on `id`; `priority` ranks high→none (`priority_rank`, mirroring
    // `view::priority_rank`) — a `CASE` over the enum's own words, which the registry cannot type.
    let by_due = || Sort::expr(due_order());
    let id = || Sort::by(T.id);
    let prank = || Sort::expr(priority_rank(T.priority));

    let overdue = collect(due(DueFilter::Overdue), vec![by_due(), prank(), id()])?;
    let due_today = collect(due(DueFilter::Today), vec![prank(), id()])?;
    let due_week = collect(due(DueFilter::Week), vec![by_due(), id()])?;

    // Under way is a thing a person declares by reserving the task (`AMB-D-118`), so this bucket asks the
    // status field and no day at all. A start day that has come says the work *may* begin, which is a
    // different fact — reading it as this one filled the section with work nobody had picked up.
    let in_progress = collect(Pred::eq(T.status, "in_progress"), vec![id()])?;

    // The week after today: a day from tomorrow to `week_end`, or an instant from the moment tomorrow
    // begins here to the end of `week_end` — the same cut `due:week` makes, less today.
    let day_start = |d: NaiveDate| crate::time::local_day_start_utc(d).to_rfc3339_z();
    let upcoming_7d = count(
        open().and(
            (!Pred::is_blank(T.due_on))
                .and(Pred::cmp(T.due_on, ">", today_s.as_str()))
                .and(Pred::cmp(T.due_on, "<=", week_end.to_string()))
                .or((!Pred::is_blank(T.due_at))
                    .and(Pred::cmp(T.due_at, ">=", day_start(today + Duration::days(1))))
                    .and(Pred::cmp(T.due_at, "<", day_start(week_end + Duration::days(1))))),
        ),
    )?;

    let no_due = count(due(DueFilter::None))?;

    // The instant's day is its first ten characters (a fixed-width UTC RFC3339) — a derivation over the
    // column, which the layer names (`Col::day`), so the comparison is an ordinary typed one.
    let completed_today =
        count(Pred::eq(T.status, "done").and(Pred::eq(T.completed_at.day(), today_s.as_str())))?;

    Ok(StatusBucketIds {
        overdue,
        due_today,
        due_week,
        in_progress,
        upcoming_7d,
        no_due,
        completed_today,
    })
}

// ───────────────────── write-side set and graph twins ─────────────────────
//
// The set and graph reads a mutation needs: the ref resolvers, the cascade sets a
// delete fans out to, and the reachability that guards a dependency cycle. Each answers its
// question **from the truth source**, inside the operation's `BEGIN IMMEDIATE` transaction
// (`super::WriteTx::conn`) — a set another writer may already have changed must not be read outside
// the transaction that acts on it. Liveness of a single task is `task_live`; the `before` snapshot a
// field diff needs is a single-record loader (below).
//
// Every one of these answers "what is there now", which is the only question a row can answer: a
// delete takes the row out, so there is nothing to filter for liveness. Ids come back ascending, which
// is the order a caller collapsing a hit set (`ops::pick_id`) or fanning a cascade out relies on.

/// The dimension's columns, and its values' — unaliased, the tables name themselves.
const DIM: col::dimension::Cols = col::dimension::ALL;
const DVAL: col::dimension_value::Cols = col::dimension_value::ALL;

/// The order a classification reference resolves in: the **key**, then the **slug**, then the **name**
/// (`AMB-D-735`). The tiers are asked one at a time and the first that matches anything is the whole
/// answer, so the stable side wins outright — a slug that happens to spell some other axis's name
/// cannot make the reference ambiguous, and neither can a name that reads like a key. `scope` narrows
/// every tier alike (a project, an axis); the name tier is the caller's own predicate, because an exact
/// name and a case-folded one are different questions and only the caller knows which it is asking.
///
/// The slug tier is matched byte-exact: a slug is lower-case by construction (`ops::dimension`), so a
/// reference that is not lower-case is not one, and folding here would only invent hits. A caller whose
/// name tier folds case does it with `Col::lower` against an ASCII-folded reference — SQLite's `LOWER()`
/// folds ASCII only, and Rust's full-Unicode `to_lowercase` would compare against a column SQLite left
/// alone.
fn key_slug_then_name(
    conn: &Connection,
    kind: crate::idref::RefKind,
    id: Col<Int, NotNull>,
    slug: Col<SqlText, Nullable>,
    name_tier: Pred,
    scope: Option<Pred>,
    reference: &str,
) -> Result<Vec<i64>> {
    let key_tier = crate::ops::parse_id_ref(kind, reference).map(|n| Pred::eq(id, n));
    for tier in [key_tier, Some(Pred::eq(slug, reference)), Some(name_tier)].into_iter().flatten() {
        let pred = match &scope {
            Some(s) => tier.and(s.clone()),
            None => tier,
        };
        let ids = select_ids(conn, id, Some(&pred))?;
        if !ids.is_empty() {
            return Ok(ids);
        }
    }
    Ok(Vec::new())
}

/// Live dimension ids matching `reference` as a **key**, a **slug** or an **exact name**
/// ([`key_slug_then_name`]), scoped to `project_id` when given (pass `None` to resolve across the
/// store). The caller collapses the hit set with `ops::pick_id`
/// (0 = not-found / 1 = resolved / many = ambiguous).
pub fn resolve_dimension_in(
    conn: &Connection,
    project_id: Option<i64>,
    reference: &str,
) -> Result<Vec<i64>> {
    key_slug_then_name(
        conn,
        crate::idref::RefKind::Dimension,
        DIM.id,
        DIM.slug,
        Pred::eq(DIM.name, reference),
        project_id.map(|pid| Pred::eq(DIM.project_id, pid)),
        reference,
    )
}

/// Dimension ids matching `reference` as a key, a slug or a **case-insensitive** name
/// ([`key_slug_then_name`]), across the store — what `dim:<axis>=…` resolves its axis with. Names are
/// per-project, so a name shared by two projects resolves to both, and the filter ORs them (see
/// `query::ResolvedDimension`); that is why this returns every hit rather than collapsing with
/// `ops::pick_id` the way [`resolve_dimension_in`] does. An empty result is the caller's error to raise:
/// an unresolvable axis must not read as "nothing matched".
pub fn resolve_dimension_by_ref(conn: &Connection, reference: &str) -> Result<Vec<i64>> {
    key_slug_then_name(
        conn,
        crate::idref::RefKind::Dimension,
        DIM.id,
        DIM.slug,
        Pred::eq(DIM.name.lower(), reference.to_ascii_lowercase()),
        None,
        reference,
    )
}

/// The dimensions designated as the time axis (`role: time_axis`) — what `time_axis:` resolves to, since
/// it names the *role*, not an axis (a store carries one per project).
pub fn time_axis_dimensions(conn: &Connection) -> Result<Vec<i64>> {
    select_ids(conn, DIM.id, Some(&Pred::eq(DIM.role, "time_axis")))
}

/// Of the given axes, the ones that classify `side` at all (`applies_to`, `AMB-D-789`). `dim:` and
/// `time_axis:` narrow their resolved axes through this, so a token written on the side an axis does not
/// classify is refused rather than answered with an empty page — the two readings zero rows would
/// otherwise carry at once. An axis name is per-project, so a reference reaching several projects keeps
/// whichever of them classify this side and drops the rest.
pub fn dimensions_classifying(
    conn: &Connection,
    ids: &[i64],
    side: crate::model::ClassifiedSide,
) -> Result<Vec<i64>> {
    let pred = Pred::is_in(DIM.id, ids.iter().copied())
        .and(Pred::is_in(DIM.applies_to, side.accepted().iter().map(|a| a.as_str())));
    select_ids(conn, DIM.id, Some(&pred))
}

/// Value ids of the given dimensions matching `reference` as a key or a case-insensitive name — the
/// value half of [`resolve_dimension_by_ref`], scoped to the axes that reference already resolved to.
/// No axis is no value: an empty axis set matches nothing, rather than widening to every value.
pub fn resolve_dimension_value_by_ref(
    conn: &Connection,
    dimension_ids: &[i64],
    reference: &str,
) -> Result<Vec<i64>> {
    key_slug_then_name(
        conn,
        crate::idref::RefKind::DimensionValue,
        DVAL.id,
        DVAL.slug,
        Pred::eq(DVAL.name.lower(), reference.to_ascii_lowercase()),
        Some(Pred::is_in(DVAL.dimension_id, dimension_ids.iter().copied())),
        reference,
    )
}

/// Live value ids of one dimension matching `reference` as a key, a slug or an exact name. Collapsed by
/// the caller with `ops::pick_id`, like [`resolve_dimension_in`].
pub fn resolve_dimension_value_in(
    conn: &Connection,
    dimension_id: i64,
    reference: &str,
) -> Result<Vec<i64>> {
    key_slug_then_name(
        conn,
        crate::idref::RefKind::DimensionValue,
        DVAL.id,
        DVAL.slug,
        Pred::eq(DVAL.name, reference),
        Some(Pred::eq(DVAL.dimension_id, dimension_id)),
        reference,
    )
}

/// The axis of `project_id` carrying `slug`, or `None`. What the write door asks before it writes one
/// (`ops::dimension`), so a collision comes back as a sentence naming the axis that already holds the
/// slug rather than as a constraint violation raised by the table underneath.
pub fn dimension_id_by_slug(conn: &Connection, project_id: i64, slug: &str) -> Result<Option<i64>> {
    first_id(conn, DIM.id, &Pred::eq(DIM.slug, slug).and(Pred::eq(DIM.project_id, project_id)))
}

/// The value of `dimension_id` carrying `slug`, or `None` — [`dimension_id_by_slug`]'s counterpart, one
/// axis wide, because that is how far a value's slug is unique.
pub fn dimension_value_id_by_slug(
    conn: &Connection,
    dimension_id: i64,
    slug: &str,
) -> Result<Option<i64>> {
    first_id(conn, DVAL.id, &Pred::eq(DVAL.slug, slug).and(Pred::eq(DVAL.dimension_id, dimension_id)))
}

/// The dimension a value belongs to, or `None` when there is no such value — the
/// starting point of every value operation (a value carries its axis, so the axis need not be passed
/// around).
pub fn dimension_id_of_value(conn: &Connection, value_id: i64) -> Result<Option<i64>> {
    scalar_by_id(conn, DVAL.id, DVAL.dimension_id, value_id)
}

/// The value of the project's time axis whose period covers `date`, or `None` — the "current era" a new
/// task, and a decision newly recorded, are placed on by default. Only a `role: time_axis` dimension has
/// periods that mean anything, and only a value with at least one endpoint set covers any date at all
/// (`DimensionValue::covers`: both ends open ⇒ covers nothing); an open end is unbounded on that side.
/// Ties — overlapping windows, or a store with more than one time axis — resolve on the first axis in
/// dimension order, then the axis's own value order (`order_key` when ordered, id when not).
/// [`crate::store::Store::add_task`] and [`crate::store::Store::add_decision`] read this **inside** their
/// write transaction, so the era each assigns and the row it assigns it to commit together.
pub fn current_time_axis_value(
    conn: &Connection,
    project_id: i64,
    date: NaiveDate,
) -> Result<Option<i64>> {
    const D: col::dimension::Cols = col::dimension::of("d");
    const V: col::dimension_value::Cols = col::dimension_value::of("v");
    let day = date.format("%Y-%m-%d").to_string();
    let day = day.as_str();
    // A value with both ends open covers nothing (`DimensionValue::covers`), and an open end is
    // unbounded on its side — said in the store's own reading of an unwritten day (`is_blank`), so this
    // and the `due:` filters cannot come to disagree about what "no day" is.
    let has_a_period = (!Pred::is_blank(V.start_on)).or(!Pred::is_blank(V.end_on));
    let covers_day = Pred::is_blank(V.start_on)
        .or(Pred::cmp(V.start_on, "<=", day))
        .and(Pred::is_blank(V.end_on).or(Pred::cmp(V.end_on, ">=", day)));
    let pred = Pred::eq(D.project_id, project_id)
        .and(Pred::eq(D.role, "time_axis"))
        .and(has_a_period)
        .and(covers_day);

    let mut sel = Select::new();
    let id = sel.col(V.id);
    let mut sql = Sql::from(&sel, V.table);
    sql.join(D.table, same(D.id, V.dimension_id));
    // The tiebreak is the first axis in dimension order, then the axis's own
    // value order (`order_key` when ordered, id when not) — a `CASE` over the columns, which is a
    // derivation rather than a comparison, so it is written out. It binds nothing.
    sql.push_where(Some(&pred))
        .order_by([
            Sort::by(D.order_key),
            Sort::expr(format!(
                "CASE WHEN {} THEN {} ELSE {} END",
                D.ordered.to_sql(),
                V.order_key.to_sql(),
                V.id.to_sql()
            )),
            Sort::by(V.id),
        ])
        .limit(1);
    conn.query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| id.get(r))
        .optional()
        .map_err(StoreEngineError::from)
}

/// The live values of one dimension — the subtree [`crate::ops::dimension::delete`] deletes
/// child-first, each value taking the task assignments that name it. **Every** value, closed ones
/// included: an axis that is going takes all of them, and a closed value is a live row like any other
/// (`AMB-D-829`).
pub fn dimension_value_ids(conn: &Connection, dimension_id: i64) -> Result<Vec<i64>> {
    select_ids(conn, DVAL.id, Some(&Pred::eq(DVAL.dimension_id, dimension_id)))
}

/// The values of one dimension a record can still be filed under — [`dimension_value_ids`] without the
/// closed ones (`AMB-D-829`). What the guards asking "does this axis still offer anything" read: an axis
/// whose values are all closed offers nothing, however many rows it holds, so `required` may not be
/// raised on it and its last open value may not be deleted out from under the flag.
///
/// The `closed` column bites on every axis, not only a `role: closable` one. Only that role can have a
/// value closed in the first place ([`crate::ops::dimension::value_set_closed`]), and an axis that loses
/// the role afterwards keeps whatever was closed under it closed — reopening is what is free, on any
/// axis, so nothing is ever stranded.
pub fn open_dimension_value_ids(conn: &Connection, dimension_id: i64) -> Result<Vec<i64>> {
    let pred = Pred::eq(DVAL.dimension_id, dimension_id).and(Pred::eq(DVAL.closed, false));
    select_ids(conn, DVAL.id, Some(&pred))
}

/// The live assignments of `task_id` on `dimension_id`, whatever values they name. On a single-select
/// axis `ops::dimension::set` reads this to delete the outgoing assignment in the same transaction as
/// the incoming one — the `(task, dimension)` one-row invariant is only an invariant if the two writes
/// commit together. It is a set rather than a row for two reasons that now sit side by side: a
/// multi-select axis legitimately holds several (`AMB-D-826`), and on a single-select one a store that
/// broke the invariant must not have the extra assignment silently kept.
pub fn assignment_ids_on_axis(
    conn: &Connection,
    task_id: i64,
    dimension_id: i64,
) -> Result<Vec<i64>> {
    const TV: col::task_dimension_value::Cols = col::task_dimension_value::ALL;
    let pred = Pred::eq(TV.task_id, task_id).and(Pred::eq(TV.dimension_id, dimension_id));
    select_ids(conn, TV.id, Some(&pred))
}

/// The live assignment of `task_id` to exactly `value_id`, or `None` — what makes
/// `ops::dimension::set` idempotent (re-assigning the same value is a noop) and `unset` a lookup.
pub fn assignment_id(
    conn: &Connection,
    task_id: i64,
    value_id: i64,
) -> Result<Option<i64>> {
    const TV: col::task_dimension_value::Cols = col::task_dimension_value::ALL;
    first_id(conn, TV.id, &Pred::eq(TV.task_id, task_id).and(Pred::eq(TV.value_id, value_id)))
}

/// The live assignment of `decision_id` on `dimension_id` — [`assignment_ids_on_axis`]'s twin, read by
/// `ops::dimension::set_on_decision` so the outgoing assignment goes in the same transaction as the
/// incoming one. A set for the same reason: the `(decision, dimension)` one-row invariant is only an
/// invariant if a store that broke it is not silently left holding the extra row.
pub fn decision_assignment_ids_on_axis(
    conn: &Connection,
    decision_id: i64,
    dimension_id: i64,
) -> Result<Vec<i64>> {
    const DV: col::decision_dimension_value::Cols = col::decision_dimension_value::ALL;
    let pred = Pred::eq(DV.decision_id, decision_id).and(Pred::eq(DV.dimension_id, dimension_id));
    select_ids(conn, DV.id, Some(&pred))
}

/// The live assignment of `decision_id` to exactly `value_id`, or `None` — [`assignment_id`]'s twin,
/// what makes `set_on_decision` idempotent and `unset_on_decision` a lookup.
pub fn decision_assignment_id(
    conn: &Connection,
    decision_id: i64,
    value_id: i64,
) -> Result<Option<i64>> {
    const DV: col::decision_dimension_value::Cols = col::decision_dimension_value::ALL;
    first_id(
        conn,
        DV.id,
        &Pred::eq(DV.decision_id, decision_id).and(Pred::eq(DV.value_id, value_id)),
    )
}

/// Can `from` reach `target` by walking live dependency edges (`task_id → blocked_by_id`)? A recursive
/// CTE whose `UNION` dedups the frontier, so an already-cyclic store terminates instead of looping; the
/// seed is `from` itself, so `reaches(x, x)` is `true`. This is the cycle guard of
/// [`crate::ops::dependency::add`]: an edge `a → b` closes a cycle iff `b` already reaches `a`. Reading
/// it inside the write transaction is the point — two concurrent adds that each saw an acyclic graph can
/// commit a cycle between them.
pub fn dependency_reaches(conn: &Connection, from: i64, target: i64) -> Result<bool> {
    const D: col::task_dependency::Cols = col::task_dependency::of("d");
    // The frontier `reach` is the statement's own table — it exists for the length of the query and the
    // registry has never heard of it, so its column is the one thing here named in text. The edges it
    // walks are the registry's, and the two ids go in through the statement's bind seam.
    let mut sql = Sql::new("WITH RECURSIVE reach(id) AS ( SELECT ");
    sql.bind(from).push(format!(
        " UNION SELECT {} FROM task_dependency d JOIN reach r ON {} = r.id ) \
         SELECT EXISTS (SELECT 1 FROM reach WHERE id = ",
        D.blocked_by_id.to_sql(),
        D.task_id.to_sql()
    ));
    sql.bind(target).push(")");
    conn.query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| r.get::<_, bool>(0))
        .map_err(StoreEngineError::from)
}

/// The live dependency edge `task_id → blocked_by_id`, or `None` — what makes `add` idempotent and
/// `remove` a lookup.
pub fn dependency_id(
    conn: &Connection,
    task_id: i64,
    blocked_by_id: i64,
) -> Result<Option<i64>> {
    const D: col::task_dependency::Cols = col::task_dependency::ALL;
    first_id(conn, D.id, &Pred::eq(D.task_id, task_id).and(Pred::eq(D.blocked_by_id, blocked_by_id)))
}


/// The projects on the far side of every edge this task has — its dependencies (in both directions), the
/// decisions linked to it, and the axes it is classified on. `None` is a peer sitting in the inbox (no
/// project of its own). This is what [`crate::ops::task::move_to`] asks before re-homing a task: an edge
/// that was legal when it was drawn (both ends in one project) becomes a project-crossing one the moment
/// one end moves, so the no-crossing invariant has to be re-checked against the destination rather than
/// only at creation. Costs the task's own edges, never the tables.
pub fn edge_peer_projects(conn: &Connection, task_id: i64) -> Result<Vec<Option<i64>>> {
    const D: col::task_dependency::Cols = col::task_dependency::of("d");
    const T: col::task::Cols = col::task::of("t");
    const L: col::decision_task_link::Cols = col::decision_task_link::of("l");
    const K: col::decision::Cols = col::decision::of("k");
    const V: col::task_dimension_value::Cols = col::task_dimension_value::of("v");
    const M: col::dimension::Cols = col::dimension::of("m");

    // Four arms, one column: the project the peer sits in. Each arm builds its own projection, and the
    // slots they hand back are the same type — which is the layer holding the arms to one row shape.
    let (project, sql) = Union::all(|sel| {
        let project = sel.col(T.project_id);
        let mut tail = Sql::from_table(D.table);
        tail.join(T.table, same(T.id, D.blocked_by_id))
            .push_where(Some(&Pred::eq(D.task_id, task_id)));
        (project, tail)
    })
    .arm(|sel| {
        let project = sel.col(T.project_id);
        let mut tail = Sql::from_table(D.table);
        tail.join(T.table, same(T.id, D.task_id))
            .push_where(Some(&Pred::eq(D.blocked_by_id, task_id)));
        (project, tail)
    })
    .arm(|sel| {
        // A decision always sits in a project; a task in the inbox does not — and one union has one row
        // shape, so the arm that cannot be absent is the one that widens.
        let project = sel.col(K.project_id.nullable());
        let mut tail = Sql::from_table(L.table);
        tail.join(K.table, same(K.id, L.decision_id))
            .push_where(Some(&Pred::eq(L.task_id, task_id)));
        (project, tail)
    })
    .arm(|sel| {
        // The axis a classification puts the task on. An assignment names a value by its axis, and reading
        // that axis is reading another project's vocabulary — so it is a peer like any other. The
        // assignment carries the axis id itself, so the value table need not be walked. An axis always
        // sits in a project, and widens like the decision arm.
        let project = sel.col(M.project_id.nullable());
        let mut tail = Sql::from_table(V.table);
        tail.join(M.table, same(M.id, V.dimension_id))
            .push_where(Some(&Pred::eq(V.task_id, task_id)));
        (project, tail)
    })
    .into_parts();

    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| project.get(r))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<Option<i64>>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// The live tasks of one project — part of the subtree [`crate::ops::project::delete`] deletes
/// child-first: deleting a project deletes its tasks rather than orphaning them, and `task.project_id`
/// is `RESTRICT`, so the tasks must go first or the delete fails.
pub fn task_ids_in_project(conn: &Connection, project_id: i64) -> Result<Vec<i64>> {
    const TA: col::task::Cols = col::task::ALL;
    select_ids(conn, TA.id, Some(&Pred::eq(TA.project_id, project_id)))
}

/// The live decisions of one project — the rest of that subtree (`decision.project_id` is `RESTRICT`
/// too, so `project delete` deletes them itself; each takes its own comments, edges and links along).
pub fn decision_ids_in_project(conn: &Connection, project_id: i64) -> Result<Vec<i64>> {
    const D: col::decision::Cols = col::decision::ALL;
    select_ids(conn, D.id, Some(&Pred::eq(D.project_id, project_id)))
}

/// The live dimensions of one project — likewise `RESTRICT`, and deleting one takes its values and the
/// task assignments on them.
pub fn dimension_ids_in_project(conn: &Connection, project_id: i64) -> Result<Vec<i64>> {
    select_ids(conn, DIM.id, Some(&Pred::eq(DIM.project_id, project_id)))
}

// ── The child sets a delete op sweeps itself (`AMB-D-403`) ──
// A row that stands for a concept is deleted by the op, never by a constraint: the op reads the
// children's ids and deletes them one by one, ahead of the parent. Reading the ids is the point —
// it is what puts the deletion in reach of the code, so what goes can be told and not merely happen.
// Each set is read **inside the deleting transaction**, or a child another writer added in between
// is missed.

/// The live comments of one task — deleted by the task's delete op, which also needs each id to sweep
/// the **attachments** hanging off that comment (polymorphic, so no constraint can carry them).
pub fn task_comment_ids(conn: &Connection, task_id: i64) -> Result<Vec<i64>> {
    const C: col::task_comment::Cols = col::task_comment::ALL;
    select_ids(conn, C.id, Some(&Pred::eq(C.task_id, task_id)))
}

/// The live comments of one decision — the `decision` twin of [`task_comment_ids`], for the same
/// delete and the same polymorphic-attachment sweep.
pub fn decision_comment_ids(conn: &Connection, decision_id: i64) -> Result<Vec<i64>> {
    const C: col::decision_comment::Cols = col::decision_comment::ALL;
    select_ids(conn, C.id, Some(&Pred::eq(C.decision_id, decision_id)))
}

/// The live dependency edges one task is an endpoint of — **both** ends. An edge names a blocker and
/// the task it blocks, and deleting either end leaves the edge pointing at nothing, so a task's delete
/// op takes the edges into it as well as the edges out of it.
pub fn task_dependency_ids(conn: &Connection, task_id: i64) -> Result<Vec<i64>> {
    const D: col::task_dependency::Cols = col::task_dependency::ALL;
    let pred = Pred::eq(D.task_id, task_id).or(Pred::eq(D.blocked_by_id, task_id));
    select_ids(conn, D.id, Some(&pred))
}

/// The live commit anchors of one task — the SHAs it records, deleted with it.
pub fn task_commit_ids(conn: &Connection, task_id: i64) -> Result<Vec<i64>> {
    const TC: col::task_commit::Cols = col::task_commit::ALL;
    select_ids(conn, TC.id, Some(&Pred::eq(TC.task_id, task_id)))
}

/// The live dimension assignments of one task — what the task is classified as, on every axis at once.
pub fn assignment_ids_of_task(conn: &Connection, task_id: i64) -> Result<Vec<i64>> {
    const TV: col::task_dimension_value::Cols = col::task_dimension_value::ALL;
    select_ids(conn, TV.id, Some(&Pred::eq(TV.task_id, task_id)))
}

/// The live assignments naming one dimension value — the tasks classified as it. Sweeping a dimension
/// value by value covers its axis as a whole: an assignment always names a value of the axis it names.
pub fn assignment_ids_of_value(conn: &Connection, value_id: i64) -> Result<Vec<i64>> {
    const TV: col::task_dimension_value::Cols = col::task_dimension_value::ALL;
    select_ids(conn, TV.id, Some(&Pred::eq(TV.value_id, value_id)))
}

/// The live dimension assignments of one decision — what the decision is classified as, on every axis at
/// once. [`assignment_ids_of_task`]'s twin, swept by the decision's delete op.
pub fn decision_assignment_ids_of_decision(
    conn: &Connection,
    decision_id: i64,
) -> Result<Vec<i64>> {
    const DV: col::decision_dimension_value::Cols = col::decision_dimension_value::ALL;
    select_ids(conn, DV.id, Some(&Pred::eq(DV.decision_id, decision_id)))
}

/// The live decision assignments naming one dimension value — [`assignment_ids_of_value`]'s twin.
/// A value's delete sweeps both sides, or its `RESTRICT` reference stops the delete outright.
pub fn decision_assignment_ids_of_value(conn: &Connection, value_id: i64) -> Result<Vec<i64>> {
    const DV: col::decision_dimension_value::Cols = col::decision_dimension_value::ALL;
    select_ids(conn, DV.id, Some(&Pred::eq(DV.value_id, value_id)))
}

/// The live decision⇄task links of one task — the decisions it rests on, from the task's side.
pub fn decision_task_link_ids_of_task(conn: &Connection, task_id: i64) -> Result<Vec<i64>> {
    const L: col::decision_task_link::Cols = col::decision_task_link::ALL;
    select_ids(conn, L.id, Some(&Pred::eq(L.task_id, task_id)))
}

/// The live decision⇄task links of one decision — the same edges from the decision's side.
pub fn decision_task_link_ids_of_decision(
    conn: &Connection,
    decision_id: i64,
) -> Result<Vec<i64>> {
    const L: col::decision_task_link::Cols = col::decision_task_link::ALL;
    select_ids(conn, L.id, Some(&Pred::eq(L.decision_id, decision_id)))
}

/// The live decision→decision edges one decision is an endpoint of — **both** ends, so the edges it
/// drew and the edges naming it go together and nothing is left pointing at a decision that is gone.
pub fn decision_edge_ids(conn: &Connection, decision_id: i64) -> Result<Vec<i64>> {
    const E: col::decision_edge::Cols = col::decision_edge::ALL;
    let pred =
        Pred::eq(E.decision_id, decision_id).or(Pred::eq(E.target_decision_id, decision_id));
    select_ids(conn, E.id, Some(&pred))
}

/// The live `(decision, task)` link, or `None` — what makes `ops::decision::link` idempotent and
/// `unlink` a lookup. The `(decision_id, task_id)` twin of [`dependency_id`].
pub fn decision_task_link_id(
    conn: &Connection,
    decision_id: i64,
    task_id: i64,
) -> Result<Option<i64>> {
    const L: col::decision_task_link::Cols = col::decision_task_link::ALL;
    first_id(conn, L.id, &Pred::eq(L.decision_id, decision_id).and(Pred::eq(L.task_id, task_id)))
}

/// The live tasks that depend directly on `blocker_id` and are **now ready** — the unblock signal the CLI
/// emits after marking a blocker done. Ready is [`reserve_blockers`] being empty, the same predicate the
/// reserve guard uses, so the signal and the guard cannot drift apart. This must be read **after** the
/// blocker's `done` has committed: a dependent is only newly ready because that write landed.
pub fn newly_ready_by(conn: &Connection, blocker_id: i64) -> Result<Vec<i64>> {
    const D: col::task_dependency::Cols = col::task_dependency::of("d");
    let mut sel = Select::new();
    sel.distinct();
    let dependent = sel.col(D.task_id);
    // The task is joined to keep a dependent that is gone out of the signal, not for a column of its own.
    let mut sql = Sql::from(&sel, D.table);
    sql.join(T.table, same(T.id, D.task_id))
        .push_where(Some(&Pred::eq(D.blocked_by_id, blocker_id)))
        .order_by([Sort::by(D.task_id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let dependents = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| dependent.get(r))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<i64>>>()
        .map_err(StoreEngineError::from)?;
    let mut ready = Vec::new();
    // The reference day and instant the guard would judge against, taken once for the whole sweep so
    // every dependent is measured against the same "today" and "now".
    let (today, now) = (crate::time::today(), crate::time::Timestamp::now());
    for task_id in dependents {
        if reserve_blockers(conn, task_id, today, now)?.is_empty() {
            ready.push(task_id);
        }
    }
    Ok(ready)
}


// ───────────────────────── single-record loaders ─────────────────────────
//
// One record, read by id, straight from the truth source. These are what a mutation needs before it
// writes: the `before` snapshot its field diff is computed against, and the record it is about to
// change. Reading `before` inside the operation's `BEGIN IMMEDIATE` transaction
// (`super::WriteTx::conn`) is what lets a command hold no lock of its own.
//
// A row exists ⇒ it is live, so none of these filters for liveness and none needs to: the delete is
// physical. What makes a `before` snapshot readable at all is the transaction, not a retained row —
// the operation reads the record before its own DELETE, and once that commits there is nothing left
// to read.

/// The `task` record with this id. `None` when no such row exists.
pub fn task(conn: &Connection, id: i64) -> Result<Option<crate::model::Task>> {
    super::hydrate::row_by_id(conn, "task", id, super::hydrate::task_row)
}

/// The `project` record with this id.
pub fn project(conn: &Connection, id: i64) -> Result<Option<crate::model::Project>> {
    super::hydrate::row_by_id(conn, "project", id, super::hydrate::project_row)
}

/// The `decision` record with this id.
pub fn decision(conn: &Connection, id: i64) -> Result<Option<crate::model::Decision>> {
    super::hydrate::row_by_id(conn, "decision", id, super::hydrate::decision_row)
}

/// The `dimension` record with this id.
pub fn dimension(conn: &Connection, id: i64) -> Result<Option<crate::model::Dimension>> {
    super::hydrate::row_by_id(conn, "dimension", id, super::hydrate::dimension_row)
}

/// The `dimension_value` record with this id.
pub fn dimension_value(
    conn: &Connection,
    id: i64,
) -> Result<Option<crate::model::DimensionValue>> {
    super::hydrate::row_by_id(conn, "dimension_value", id, super::hydrate::dimension_value_row)
}

/// The `task_dimension_value` assignment with this id.
pub fn task_dimension_value(
    conn: &Connection,
    id: i64,
) -> Result<Option<crate::model::TaskDimensionValue>> {
    super::hydrate::row_by_id(
        conn,
        "task_dimension_value",
        id,
        super::hydrate::task_dimension_value_row,
    )
}

/// The `decision_dimension_value` assignment with this id.
pub fn decision_dimension_value(
    conn: &Connection,
    id: i64,
) -> Result<Option<crate::model::DecisionDimensionValue>> {
    super::hydrate::row_by_id(
        conn,
        "decision_dimension_value",
        id,
        super::hydrate::decision_dimension_value_row,
    )
}

/// The `task_dependency` edge with this id.
pub fn task_dependency(
    conn: &Connection,
    id: i64,
) -> Result<Option<crate::model::TaskDependency>> {
    super::hydrate::row_by_id(conn, "task_dependency", id, super::hydrate::task_dependency_row)
}

/// The live `task_commit` row for `(task_id, sha)`, or `None` — what makes `ops::commit::add`
/// idempotent and `remove` a lookup. The `sha` is expected already normalised (lower-case, full
/// length); the UNIQUE index `task_commit_task_sha` guarantees at most one row.
pub fn task_commit_id(conn: &Connection, task_id: i64, sha: &str) -> Result<Option<i64>> {
    const C: col::task_commit::Cols = col::task_commit::ALL;
    first_id(conn, C.id, &Pred::eq(C.task_id, task_id).and(Pred::eq(C.sha, sha)))
}

/// The `task_commit` with this id.
pub fn task_commit(conn: &Connection, id: i64) -> Result<Option<crate::model::TaskCommit>> {
    super::hydrate::row_by_id(conn, "task_commit", id, super::hydrate::task_commit_row)
}

/// The commit SHAs recorded on one task, **oldest first** (`created_at ASC, id ASC` — ids are handed
/// out in creation order, so the id tiebreak agrees with `created_at`). Seeks the task's own rows via
/// the `task_commit_by_task` index. Whole records, so the mapping is `hydrate::task_commit_row` (one
/// row→model definition shared with the by-id load and the reverse projection) over a `SELECT *` — the
/// same raw shape [`super::hydrate::rows`] uses for the same reason: the mapping reads each column by
/// name, so the column list is not enumerated here.
pub fn task_commits(conn: &Connection, task_id: i64) -> Result<Vec<crate::model::TaskCommit>> {
    let mut stmt = conn
        .prepare("SELECT * FROM task_commit WHERE task_id = ?1 ORDER BY created_at, id")
        .map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map([task_id], super::hydrate::task_commit_row)
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// The session a task was made in, or `None` for a task nobody made in a pane (`AMB-D-897`). Seeks the
/// task's own row through the UNIQUE `task_made_in_by_task` index, which is what says there is at most
/// one to find.
pub fn task_made_in(conn: &Connection, task_id: i64) -> Result<Option<crate::model::TaskMadeIn>> {
    first_row(conn, "task_made_in", "task_id", task_id, super::hydrate::task_made_in_row)
}

/// The id of that row, for the delete that has to take it before the task goes (`ops::task::delete`).
pub fn task_made_in_id(conn: &Connection, task_id: i64) -> Result<Option<i64>> {
    const C: col::task_made_in::Cols = col::task_made_in::ALL;
    first_id(conn, C.id, &Pred::eq(C.task_id, task_id))
}

/// The decision's side of [`task_made_in`].
pub fn decision_made_in(
    conn: &Connection,
    decision_id: i64,
) -> Result<Option<crate::model::DecisionMadeIn>> {
    first_row(conn, "decision_made_in", "decision_id", decision_id, super::hydrate::decision_made_in_row)
}

/// The decision's side of [`task_made_in_id`].
pub fn decision_made_in_id(conn: &Connection, decision_id: i64) -> Result<Option<i64>> {
    const C: col::decision_made_in::Cols = col::decision_made_in::ALL;
    first_id(conn, C.id, &Pred::eq(C.decision_id, decision_id))
}

/// The one row of `table` whose `key` column is `owner`, mapped whole — a `SELECT *` for the reason
/// [`super::hydrate::rows`] uses one: the mapping reads each column by name, so the list is not
/// enumerated a second time here.
fn first_row<T>(
    conn: &Connection,
    table: &str,
    key: &str,
    owner: i64,
    map: fn(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<Option<T>> {
    let mut stmt = conn
        .prepare(&format!("SELECT * FROM {table} WHERE {key} = ?1 LIMIT 1"))
        .map_err(StoreEngineError::from)?;
    let mut rows = stmt.query_map([owner], map).map_err(StoreEngineError::from)?;
    let found = rows.next().transpose().map_err(StoreEngineError::from)?;
    Ok(found)
}

/// A nullable key as a predicate: an id seeks the row naming it, and `None` seeks the rows that name
/// nobody. It answers the layer half of a secret's address (`AMB-D-601`) — a project's id, or the
/// **device** row, whose key is NULL — and the owner half of a [`secret_row_id`]'s, where NULL says the
/// area itself holds the secret rather than any row inside it.
///
/// A branch rather than a bound parameter, because `key = NULL` is never true in SQL — a lookup that
/// bound the absent id would quietly answer "no such row" for every row there is without one.
fn at_layer<N: Nullability>(key: Col<Int, N>, project_id: Option<i64>) -> Pred {
    match project_id {
        Some(id) => Pred::eq(key, id),
        None => Pred::is_null(key),
    }
}

/// The live `secret` row id for `(project_id, area, owner_id, field_key)`, or `None` — what makes a
/// secret write an upsert (find-then-update) and a clear a lookup. Two of the four are nullable and both
/// go through [`at_layer`]: `project_id` is the layer, and
/// `owner_id` is the row inside the area, absent where the area itself holds the secret. The
/// `secret_address` UNIQUE index guarantees at most one project row, `secret_address_device` at most one
/// device row.
pub fn secret_row_id(
    conn: &Connection,
    project_id: Option<i64>,
    area: crate::model::SecretArea,
    owner_id: Option<i64>,
    field_key: &str,
) -> Result<Option<i64>> {
    const C: col::secret::Cols = col::secret::ALL;
    first_id(
        conn,
        C.id,
        &at_layer(C.project_id, project_id)
            .and(Pred::eq(C.area, area.as_str()))
            .and(at_layer(C.owner_id, owner_id))
            .and(Pred::eq(C.field_key, field_key)),
    )
}

/// Every live `secret` row one owner holds, **across every layer** — what a delete sweeps when the row a
/// secret hangs off goes, and what clears an area that holds its own (`owner_id` `None`). Keyed on the
/// owner alone, it takes the device row with the project ones, which is what leaves nothing behind.
pub fn secret_row_ids(
    conn: &Connection,
    area: crate::model::SecretArea,
    owner_id: Option<i64>,
) -> Result<Vec<i64>> {
    const C: col::secret::Cols = col::secret::ALL;
    select_ids(
        conn,
        C.id,
        Some(&Pred::eq(C.area, area.as_str()).and(at_layer(C.owner_id, owner_id))),
    )
}

/// The `secret` row with this id.
pub fn secret_row_by_id(conn: &Connection, id: i64) -> Result<Option<crate::model::Secret>> {
    super::hydrate::row_by_id(conn, "secret", id, super::hydrate::secret_row)
}

/// One secret field's value at this layer, or `None` when it is unset (`AMB-D-884`). The only caller that
/// wants the plaintext is the feature connecting with it; a face asks whether it is set and stops there.
pub fn secret_value(
    conn: &Connection,
    project_id: Option<i64>,
    area: crate::model::SecretArea,
    owner_id: Option<i64>,
    field_key: &str,
) -> Result<Option<String>> {
    match secret_row_id(conn, project_id, area, owner_id, field_key)? {
        Some(id) => Ok(secret_row_by_id(conn, id)?.map(|r| r.value)),
        None => Ok(None),
    }
}


// ───────────────────────── notification targets and the project rows that select them ─────────────────────────

/// The `notify_target` with this id (`AMB-D-885`).
pub fn notify_target(conn: &Connection, id: i64) -> Result<Option<crate::model::NotifyTarget>> {
    super::hydrate::row_by_id(conn, "notify_target", id, super::hydrate::notify_target_row)
}

/// Every notification target on this device, `id` ascending — the shelf, in the order the targets were
/// raised. There is no `order_key` here and no reordering with it: the shelf is short, and a row is
/// found by its kind and its name rather than by where it sits.
pub fn notify_targets(conn: &Connection) -> Result<Vec<crate::model::NotifyTarget>> {
    super::hydrate::rows(conn, "notify_target", super::hydrate::notify_target_row)
}

/// The ids of every notification target, `id` ascending.
pub fn notify_target_ids(conn: &Connection) -> Result<Vec<i64>> {
    const C: col::notify_target::Cols = col::notify_target::ALL;
    select_ids(conn, C.id, None)
}

/// The target a newly created project starts out pointing at, or `None` when no target is marked
/// (`AMB-D-885`). At most one row carries the mark — [`crate::ops::notify`] moves it rather than raising
/// a second — and the `id` order pins the pick if a store ever carries two.
pub fn default_notify_target_id(conn: &Connection) -> Result<Option<i64>> {
    const C: col::notify_target::Cols = col::notify_target::ALL;
    first_id(conn, C.id, &Pred::eq(C.is_default, true))
}

/// The ids of every target **other than** `id` that carries the default mark — what a
/// [`crate::ops::notify`] write clears so the mark stays on one row.
pub fn other_default_notify_target_ids(conn: &Connection, id: i64) -> Result<Vec<i64>> {
    const C: col::notify_target::Cols = col::notify_target::ALL;
    select_ids(conn, C.id, Some(&Pred::eq(C.is_default, true).and(Pred::ne(C.id, id))))
}

/// The live `project_notify` row id for this project, or `None` when the project has never been set up
/// — the lookup that makes writing one an upsert. `UNIQUE (project_id)` guarantees at most one.
pub fn project_notify_row_id(conn: &Connection, project_id: i64) -> Result<Option<i64>> {
    const C: col::project_notify::Cols = col::project_notify::ALL;
    first_id(conn, C.id, &Pred::eq(C.project_id, project_id))
}

/// The `project_notify` row with this id.
pub fn project_notify_row_by_id(
    conn: &Connection,
    id: i64,
) -> Result<Option<crate::model::ProjectNotify>> {
    super::hydrate::row_by_id(conn, "project_notify", id, super::hydrate::project_notify_row)
}

/// One project's notification row, or `None` when it has never been set up (`AMB-D-885`). `None` is not
/// "off": a project that has been set up and switched off has a row whose `enabled` is false, and the
/// targets and events it chose are still standing beside it.
pub fn project_notify(
    conn: &Connection,
    project_id: i64,
) -> Result<Option<crate::model::ProjectNotify>> {
    match project_notify_row_id(conn, project_id)? {
        Some(id) => project_notify_row_by_id(conn, id),
        None => Ok(None),
    }
}

/// The live `project_notify_target` row id for `(project_id, target_id)`, or `None` — what makes
/// selecting a target idempotent and deselecting it a lookup. `UNIQUE (project_id, target_id)`
/// guarantees at most one.
pub fn project_notify_target_id(
    conn: &Connection,
    project_id: i64,
    target_id: i64,
) -> Result<Option<i64>> {
    const C: col::project_notify_target::Cols = col::project_notify_target::ALL;
    first_id(
        conn,
        C.id,
        &Pred::eq(C.project_id, project_id).and(Pred::eq(C.target_id, target_id)),
    )
}

/// The targets one project's notifications are carried by, `id` ascending — whole rows, read through the
/// table's own `UNIQUE (project_id, target_id)`, whose leading column is the one sought here.
pub fn project_notify_targets(
    conn: &Connection,
    project_id: i64,
) -> Result<Vec<crate::model::ProjectNotifyTarget>> {
    let mut stmt = conn
        .prepare("SELECT * FROM project_notify_target WHERE project_id = ?1 ORDER BY id")
        .map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map([project_id], super::hydrate::project_notify_target_row)
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// The `project_notify_target` row ids that name one target, across every project — the rows a delete
/// has to clear before the target itself can go (`target_id` is `RESTRICT`), sought through
/// `project_notify_target_by_target`.
pub fn project_notify_target_ids_for_target(
    conn: &Connection,
    target_id: i64,
) -> Result<Vec<i64>> {
    const C: col::project_notify_target::Cols = col::project_notify_target::ALL;
    select_ids(conn, C.id, Some(&Pred::eq(C.target_id, target_id)))
}

/// Which projects a target carries the notifications of — the count a screen puts before a delete ("two
/// projects use this"). Ids, ascending, one per project: a project selects a target at most once
/// (`UNIQUE (project_id, target_id)`), so the rows are already the answer.
pub fn projects_using_notify_target(conn: &Connection, target_id: i64) -> Result<Vec<i64>> {
    let mut stmt = conn
        .prepare(
            "SELECT project_id FROM project_notify_target WHERE target_id = ?1 ORDER BY project_id",
        )
        .map_err(StoreEngineError::from)?;
    let ids = stmt
        .query_map([target_id], |r| r.get::<_, i64>(0))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreEngineError::from)?;
    Ok(ids)
}

/// **Is there anywhere on this device for `event` to go?** (`AMB-D-885`) — a project that reports it, is
/// switched on, and has at least one target selected.
///
/// What the tick's banner asks before it offers to start warning about days (`AMB-D-718`): with nowhere to
/// carry the warning, switching the timer on changes nothing the person would see. A device question, so
/// no reach — a project-shaped answer would offer the timer to one board and not the next.
///
/// The three conditions are read in the order they narrow: the projects that report `event` at all are
/// usually none, and each one after that is a lookup on a unique key.
pub fn any_project_reports(conn: &Connection, event: &str) -> Result<bool> {
    for project_id in projects_reporting(conn, event)? {
        let Some(notify) = project_notify(conn, project_id)? else { continue };
        if !notify.enabled {
            continue;
        }
        if !project_notify_targets(conn, project_id)?.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Which projects report one event, ascending — a project ticks an event at most once
/// (`UNIQUE (project_id, event)`), so the rows are already the answer.
fn projects_reporting(conn: &Connection, event: &str) -> Result<Vec<i64>> {
    let mut stmt = conn
        .prepare(
            "SELECT project_id FROM project_notify_event WHERE event = ?1 ORDER BY project_id",
        )
        .map_err(StoreEngineError::from)?;
    let ids = stmt
        .query_map([event], |r| r.get::<_, i64>(0))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreEngineError::from)?;
    Ok(ids)
}

/// The live `project_notify_event` row id for `(project_id, event)`, or `None` — what makes ticking an
/// event idempotent and unticking it a lookup. `UNIQUE (project_id, event)` guarantees at most one.
pub fn project_notify_event_id(
    conn: &Connection,
    project_id: i64,
    event: &str,
) -> Result<Option<i64>> {
    const C: col::project_notify_event::Cols = col::project_notify_event::ALL;
    first_id(conn, C.id, &Pred::eq(C.project_id, project_id).and(Pred::eq(C.event, event)))
}

/// The events one project reports, `id` ascending — whole rows, sought through the table's own
/// `UNIQUE (project_id, event)`. An empty answer is the project reporting nothing, which is an answer a
/// person can give (`AMB-D-885`); whether the project has been set up at all is [`project_notify`]'s.
pub fn project_notify_events(
    conn: &Connection,
    project_id: i64,
) -> Result<Vec<crate::model::ProjectNotifyEvent>> {
    let mut stmt = conn
        .prepare("SELECT * FROM project_notify_event WHERE project_id = ?1 ORDER BY id")
        .map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map([project_id], super::hydrate::project_notify_event_row)
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// Both directions of one decision's edges, as the read surfaces render them. Forward (`supersedes` /
/// `amends` / `builds_on`) is what this decision drew, and the target is resolved for **any** liveness —
/// a title of `None` means the edge dangles, which the caller renders as the unknown-name placeholder.
/// Reverse
/// (`superseded_by` / `amended_by` / `built_on_by`) is derived by looking this decision up as a target,
/// and only live decisions count: the reverse view is a projection of the forward edges, never a stored
/// flag. Each list is in edge-`id` order — the order the edges were drawn.
#[derive(Default)]
pub struct DecisionEdges {
    pub supersedes: Vec<(i64, Option<String>)>,
    pub superseded_by: Vec<(i64, String)>,
    pub amends: Vec<(i64, Option<String>)>,
    pub amended_by: Vec<(i64, String)>,
    /// The decisions this one is built on. Each carries the successor that has *overturned* the premise,
    /// if one has — the caller surfaces a decision standing on a rotten premise with it.
    pub builds_on: Vec<Premise>,
    pub built_on_by: Vec<(i64, String)>,
}

/// One premise of a decision: the target of a `builds_on` edge, plus whether it still holds.
/// `superseded_by` is the first live decision holding a `supersedes` edge at the premise — `None` when
/// the premise is current, which is the ordinary case.
pub struct Premise {
    pub id: i64,
    pub title: Option<String>,
    pub superseded_by: Option<i64>,
}

/// Read one decision's edges in both directions. The one-id case of [`edges_of_decisions`].
pub fn decision_edges(conn: &Connection, decision_id: i64) -> Result<DecisionEdges> {
    Ok(edges_of_decisions(conn, &[decision_id])?.remove(&decision_id).unwrap_or_default())
}

/// Read these decisions' edges in both directions, by decision id; a decision with no edge has no entry.
/// Two indexed reads over the whole set (`decision_edge_pair` forward, `decision_edge_by_target` reverse).
fn edges_of_decisions(conn: &Connection, decision_ids: &[i64]) -> Result<HashMap<i64, DecisionEdges>> {
    const E: col::decision_edge::Cols = col::decision_edge::of("e");
    const TD: col::decision::Cols = col::decision::of("t");

    let mut out: HashMap<i64, DecisionEdges> = HashMap::new();
    {
        let mut sel = Select::new();
        let (holder, kind, target) = (sel.col(E.decision_id), sel.col(E.kind), sel.col(E.target_decision_id));
        // The target's title comes through a `LEFT JOIN`, so its `NOT NULL` column reads back optional
        // (`Col::nullable`); the successor is a correlated subquery (`premise_successor`), which the
        // registry cannot type at all.
        let title = sel.col(TD.title.nullable());
        let successor = sel.expr::<Option<i64>>(premise_successor(E));

        let mut sql = Sql::from(&sel, E.table);
        sql.left_join(TD.table, same(TD.id, E.target_decision_id))
            .push_where(Some(&among(E.decision_id, decision_ids)))
            .order_by([Sort::by(E.id)]);

        let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
        let mut rows = stmt.query(rusqlite::params_from_iter(sql.params())).map_err(StoreEngineError::from)?;
        while let Some(r) = rows.next().map_err(StoreEngineError::from)? {
            let Some(kind) = crate::model::DecisionEdgeKind::parse(&kind.get(r)?) else { continue };
            let (id, title) = (target.get(r)?, title.get(r)?);
            let edges = out.entry(holder.get(r)?).or_default();
            match kind {
                crate::model::DecisionEdgeKind::Supersedes => edges.supersedes.push((id, title)),
                crate::model::DecisionEdgeKind::Amends => edges.amends.push((id, title)),
                crate::model::DecisionEdgeKind::BuildsOn => {
                    edges.builds_on.push(Premise { id, title, superseded_by: successor.get(r)? })
                }
            }
        }
    }
    for (target, edge) in reverse_edges_of_decisions(conn, decision_ids)? {
        let edges = out.entry(target).or_default();
        match edge.kind {
            crate::model::DecisionEdgeKind::Supersedes => edges.superseded_by.push((edge.id, edge.title)),
            crate::model::DecisionEdgeKind::Amends => edges.amended_by.push((edge.id, edge.title)),
            crate::model::DecisionEdgeKind::BuildsOn => edges.built_on_by.push((edge.id, edge.title)),
        }
    }
    Ok(out)
}

/// A live decision pointing at the one asked about, and how.
pub struct ReverseEdge {
    pub id: i64,
    pub title: String,
    pub kind: crate::model::DecisionEdgeKind,
}

/// Every live decision holding an edge at this one, of **all three kinds** — the **impact radius**: what
/// a `supersede` / `reject` / `delete` of this decision puts up for review. One indexed seek
/// (`decision_edge_by_target`), in the order the edges were drawn. Direct edges only — 1 hop, never
/// chased, because nothing here changes another decision's currency; it only tells a human/AI what to
/// re-examine. All three kinds count: a decision that superseded or amended this one stands on it just as
/// a `builds_on` does.
pub fn decision_reverse_edges(conn: &Connection, decision_id: i64) -> Result<Vec<ReverseEdge>> {
    Ok(reverse_edges_of_decisions(conn, &[decision_id])?.into_iter().map(|(_, edge)| edge).collect())
}

/// [`decision_reverse_edges`] of every one of `decision_ids` at once: each edge with the decision it points
/// at, in the order the edges were drawn.
fn reverse_edges_of_decisions(conn: &Connection, decision_ids: &[i64]) -> Result<Vec<(i64, ReverseEdge)>> {
    const E: col::decision_edge::Cols = col::decision_edge::of("e");
    const O: col::decision::Cols = col::decision::of("o");
    let mut sel = Select::new();
    let (target, kind) = (sel.col(E.target_decision_id), sel.col(E.kind));
    let (id, title) = (sel.col(O.id), sel.col(O.title));
    let mut sql = Sql::from(&sel, E.table);
    sql.join(O.table, same(O.id, E.decision_id))
        .push_where(Some(&among(E.target_decision_id, decision_ids)))
        .order_by([Sort::by(E.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok((target.get(r)?, kind.get(r)?, id.get(r)?, title.get(r)?))
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<(i64, String, i64, String)>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows
        .into_iter()
        .filter_map(|(target, kind, id, title)| {
            crate::model::DecisionEdgeKind::parse(&kind).map(|kind| (target, ReverseEdge { id, title, kind }))
        })
        .collect())
}

/// The `decision_edge` with this id.
pub fn decision_edge(conn: &Connection, id: i64) -> Result<Option<crate::model::DecisionEdge>> {
    super::hydrate::row_by_id(conn, "decision_edge", id, super::hydrate::decision_edge_row)
}

/// The live edge between this ordered pair of decisions, or `None`. At most one exists
/// (`decision_edge_pair` is UNIQUE over the live rows), which is what lets `supersede`/`amend` re-draw
/// an existing edge instead of stacking a contradicting second one on the same pair.
pub fn decision_edge_id(
    conn: &Connection,
    decision_id: i64,
    target_decision_id: i64,
) -> Result<Option<i64>> {
    const E: col::decision_edge::Cols = col::decision_edge::ALL;
    let pred = Pred::eq(E.decision_id, decision_id)
        .and(Pred::eq(E.target_decision_id, target_decision_id));
    first_id(conn, E.id, &pred)
}


/// The `decision_task_link` with this id.
pub fn decision_task_link(
    conn: &Connection,
    id: i64,
) -> Result<Option<crate::model::DecisionTaskLink>> {
    super::hydrate::row_by_id(
        conn,
        "decision_task_link",
        id,
        super::hydrate::decision_task_link_row,
    )
}

/// The `task_comment` with this id.
pub fn task_comment(conn: &Connection, id: i64) -> Result<Option<crate::model::TaskComment>> {
    super::hydrate::row_by_id(conn, "task_comment", id, super::hydrate::task_comment_row)
}

/// The `decision_comment` with this id.
pub fn decision_comment(
    conn: &Connection,
    id: i64,
) -> Result<Option<crate::model::DecisionComment>> {
    super::hydrate::row_by_id(conn, "decision_comment", id, super::hydrate::decision_comment_row)
}

/// The `attachment` with this id.
pub fn attachment(conn: &Connection, id: i64) -> Result<Option<crate::model::Attachment>> {
    super::hydrate::row_by_id(conn, "attachment", id, super::hydrate::attachment_row)
}

/// Live attachment ids on one target (task/decision), in attach order (`order_key`, then `id`) —
/// the id list behind the CLI's `attach ls`. [`attachments_for_target`] answers the same question
/// with the GUI's projection row; this one hands back ids so the caller can load whole records.
pub fn live_attachment_ids_for_target(
    conn: &Connection,
    target_type: AttachmentTarget,
    target_id: i64,
) -> Result<Vec<i64>> {
    let mut sel = Select::new();
    let id = sel.col(ATT.id);
    let mut sql = Sql::from(&sel, ATT.table);
    sql.push_where(Some(&on_target(target_type, target_id)))
        .order_by([Sort::by(ATT.order_key), Sort::by(ATT.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let ids = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| id.get(r))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<i64>>>()
        .map_err(StoreEngineError::from)?;
    Ok(ids)
}

// ───────────────────────── whole-table loaders ─────────────────────────
//
/// Every `task_comment` of the store, `id` ascending — a whole read-model table as
/// model records. What `ops::task`'s delete asserts against: that removing a task leaves no orphaned
/// comment.
pub fn all_task_comments(conn: &Connection) -> Result<Vec<crate::model::TaskComment>> {
    super::hydrate::rows(conn, "task_comment", super::hydrate::task_comment_row)
}

/// One row of the project index (`project list`), carrying the two counts the listing shows.
pub struct ProjectListRow {
    pub id: i64,
    pub name: String,
    pub color: Option<String>,
    /// `default_view` as stored (`list`/`board`/`calendar`/`timeline`).
    pub default_view: String,
    pub archived: bool,
    pub order_key: String,
    /// Live classification axes declared on this project.
    pub num_dimensions: usize,
    /// Live tasks placed in this project (placement is task-held).
    pub num_tasks: usize,
}

/// The store's live projects in `order_key` order, with their dimension and task counts folded in by
/// SQL (a correlated subquery each, not a pass per project). `include_archived` widens the set to
/// archived projects. Ties on `order_key` break on `id`.
pub fn project_list(conn: &Connection, include_archived: bool) -> Result<Vec<ProjectListRow>> {
    const P: col::project::Cols = col::project::of("p");
    let mut sel = Select::new();
    let (id, name, color) = (sel.col(P.id), sel.col(P.name), sel.col(P.color));
    let default_view = sel.col(P.default_view);
    // `COALESCE`d: a row that carries no value for the column reads as NULL.
    let archived_flag = sel.expr::<bool>(format!("COALESCE({}, 0)", P.archived.to_sql()));
    let order_key = sel.col(P.order_key);
    const DI: col::dimension::Cols = col::dimension::of("d");
    let num_dimensions = sel.count_of(Count::over(DI.table).filter(same(DI.project_id, P.id)));
    // `task.project_id` is nullable — an unplaced task is in no project — so the correlation is the
    // equality, which no `NULL` satisfies: the inbox is counted into nobody's project.
    let num_tasks = sel.count_of(Count::over(T.table).filter(same(T.project_id, P.id)));
    // Widening the set is dropping the filter, not binding a flag into it: an unfiltered read carries no
    // `WHERE` at all.
    let pred = (!include_archived).then(|| not_archived(P));
    let mut sql = Sql::from(&sel, P.table);
    sql.push_where(pred.as_ref())
        .order_by([Sort::by(P.order_key), Sort::by(P.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok(ProjectListRow {
                id: id.get(r)?,
                name: name.get(r)?,
                color: color.get(r)?,
                default_view: default_view.get(r)?,
                archived: archived_flag.get(r)?,
                order_key: order_key.get(r)?,
                num_dimensions: num_dimensions.get(r)? as usize,
                num_tasks: num_tasks.get(r)? as usize,
            })
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<ProjectListRow>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// The task-count summary of one project (`project show`), all six buckets in a single aggregate.
pub struct ProjectTaskCountsRow {
    pub total: usize,
    pub completed: usize,
    pub overdue: usize,
    pub due_today: usize,
    pub no_due: usize,
}

/// Count one project's live tasks by completion and due date, in one aggregate pass. `today` is the
/// caller's clock, so every reader buckets `overdue` / `due_today` against the same date.
///
/// `completed` is what was **carried out** (`Done` alone), while every due bucket asks whether the task is
/// still work ([`still_open`], which drops both terminals). Keeping the two apart is the whole of
/// `AMB-D-397` on this surface: a task decided against is in neither. An empty
/// `due_on` is no due date, not a date that sorts before every other — [`due_pred`] guards it the same
/// way. These counts still read `due_on` alone: a deadline at an instant (`due_at`, `AMB-D-1082`) is not
/// yet read here, so it counts as no due date.
pub fn project_task_counts(
    conn: &Connection,
    project_id: i64,
    today: NaiveDate,
) -> Result<ProjectTaskCountsRow> {
    const T: col::task::Cols = col::task::of("t");
    // Each bucket is a condition *inside* the aggregate, and a condition carries its value: `today` binds
    // where it is compared (`Select::count_if`), like it would in a `WHERE`. Nothing about the day is
    // spliced into the SQL text, and no one-row derived table has to smuggle it in.
    let today = today.to_string();
    let open = || still_open(T.status);
    let has_due = || Pred::is_not_null(T.due_on).and(Pred::ne(T.due_on, ""));

    let mut sel = Select::new();
    let total = sel.count_all();
    let completed = sel.count_if(Pred::eq(T.status, "done"));
    let overdue =
        sel.count_if(open().and(has_due()).and(Pred::cmp(T.due_on, "<", today.as_str())));
    let due_today = sel.count_if(open().and(Pred::eq(T.due_on, today.as_str())));
    let no_due = sel.count_if(open().and(Pred::is_blank(T.due_on)));

    let mut sql = Sql::from(&sel, T.table);
    sql.push_where(Some(&Pred::eq(T.project_id, project_id)));
    conn.query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| {
        Ok(ProjectTaskCountsRow {
            total: total.get(r)? as usize,
            completed: completed.get(r)? as usize,
            overdue: overdue.get(r)? as usize,
            due_today: due_today.get(r)? as usize,
            no_due: no_due.get(r)? as usize,
        })
    })
    .map_err(StoreEngineError::from)
}

/// Every live task's id and title, `id` ascending — the whole input of [`crate::validate::validate`],
/// which is a per-task field check with no joins. `project` narrows the input to one project (what a
/// closed reach may see), `None` takes them all.
pub fn live_task_titles(conn: &Connection, project: Option<i64>) -> Result<Vec<(String, String)>> {
    const TA: col::task::Cols = col::task::ALL;
    let mut sel = Select::new();
    let (id, title) = (sel.col(TA.id), sel.col(TA.title));
    // Narrowing the input is adding the filter, not binding a project into a tautology: taking them all
    // carries no `WHERE` at all, rather than a `?1 IS NULL OR …` that binds the same value twice.
    let pred = project.map(|p| Pred::eq(TA.project_id, p));
    let mut sql = Sql::from(&sel, TA.table);
    sql.push_where(pred.as_ref()).order_by([Sort::by(TA.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok((id.get(r)?.to_string(), title.get(r)?))
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<(String, String)>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

// ───────────────────────── automation: what is built ─────────────────────────
//
// Reads for the twelve definition tables. Every one of them is taken inside the building operation's
// transaction (crate::ops::automation): placing an order_key, minting an id and checking that a name is
// free are all read-then-write, and two writers that read the same answer both act on it.
//
// The run side's five tables are read further down, under a heading of their own. What is asked of them
// from here is a count — an automation with a run behind it is one whose delete is refused.

/// Every row of one definition table matching `pred`, in `order_key` then `id` order — the order a
/// screen lists them in, and the order the ops walk a subtree to delete it.
fn automation_rows<T>(
    conn: &Connection,
    table: Table,
    pred: &Pred,
    order: &[Sort],
    f: impl Fn(&Row) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let sql = automation_rows_sql(table, pred, order);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| f(r))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<T>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// The SQL [`automation_rows`] runs.
fn automation_rows_sql(table: Table, pred: &Pred, order: &[Sort]) -> Sql {
    let mut sql = Sql::new(format!("SELECT * FROM {}", table.name()));
    sql.push_where(Some(pred)).order_by(order.iter().cloned());
    sql
}

/// `name = ?` where a `None` name is the way out left unsaid — [`crate::model::DONE_EXIT`].
fn named_or_done<E: Expr<Ty = SqlText>>(col: E, name: Option<&str>) -> Pred {
    Pred::eq(col, name.unwrap_or(crate::model::DONE_EXIT))
}

/// The `automation_action` record with this id.
pub fn automation_action(conn: &Connection, id: i64) -> Result<Option<crate::model::AutomationAction>> {
    super::hydrate::row_by_id(conn, "automation_action", id, super::hydrate::automation_action_row)
}

/// **The built-in each of these actions stands for** ([`crate::model::AutomationAction::builtin`]), by the
/// action's id, read at once — `None` for an action somebody wrote. An action that is gone is not among
/// them.
pub fn automation_action_builtins(
    conn: &Connection,
    ids: impl IntoIterator<Item = i64>,
) -> Result<HashMap<i64, Option<String>>> {
    const A: col::automation_action::Cols = col::automation_action::ALL;
    scalars_by_ids(conn, A.id, A.builtin, ids)
}

/// **The library action written for one version of one built-in** (`AMB-D-964`, `AMB-D-1000`), or
/// `None` where nobody has placed that version on this store yet. There is one per key and version; the
/// oldest is taken if a race ever wrote two.
pub fn automation_action_builtin(
    conn: &Connection,
    key: &str,
    version: i64,
) -> Result<Option<crate::model::AutomationAction>> {
    const A: col::automation_action::Cols = col::automation_action::ALL;
    let pred = Pred::eq(A.builtin, key).and(Pred::eq(A.builtin_version, version));
    Ok(automation_rows(conn, A.table, &pred, &[Sort::by(A.id)], super::hydrate::automation_action_row)?
        .into_iter()
        .next())
}

/// **Every library action written for a built-in**, oldest first — one per version (`AMB-D-1000`), and
/// for the built-in that splits by an axis, one per axis of each (`AMB-D-972`).
pub fn automation_actions_builtin(conn: &Connection, key: &str) -> Result<Vec<crate::model::AutomationAction>> {
    const A: col::automation_action::Cols = col::automation_action::ALL;
    let pred = Pred::eq(A.builtin, key);
    automation_rows(conn, A.table, &pred, &[Sort::by(A.id)], super::hydrate::automation_action_row)
}

/// **The library action a built-in that splits by an axis keeps for that axis** (`AMB-D-972`), or
/// `None` where nobody has placed one on it yet. There is one per axis, since its ways out are the
/// axis's values; the oldest is taken if a race ever wrote two.
pub fn automation_action_builtin_on(
    conn: &Connection,
    key: &str,
    dimension_id: i64,
    version: i64,
) -> Result<Option<crate::model::AutomationAction>> {
    const A: col::automation_action::Cols = col::automation_action::ALL;
    let pred = Pred::eq(A.builtin, key)
        .and(Pred::eq(A.builtin_dimension_id, dimension_id))
        .and(Pred::eq(A.builtin_version, version));
    Ok(automation_rows(conn, A.table, &pred, &[Sort::by(A.id)], super::hydrate::automation_action_row)?
        .into_iter()
        .next())
}

/// **Every library action that splits by this axis** (`AMB-D-972`) — what has to follow when the axis's
/// values change.
pub fn automation_actions_splitting(
    conn: &Connection,
    dimension_id: i64,
) -> Result<Vec<crate::model::AutomationAction>> {
    const A: col::automation_action::Cols = col::automation_action::ALL;
    let pred = Pred::eq(A.builtin_dimension_id, dimension_id);
    automation_rows(conn, A.table, &pred, &[Sort::by(A.id)], super::hydrate::automation_action_row)
}

/// One row of [`split_axes_standing`]: an action, the axis it splits by, and one value of that axis —
/// its id, name and `order_key` — or `None` where it splits by no axis or the axis holds no value.
pub type SplitAxisValue = (i64, Option<i64>, Option<(i64, String, String)>);

/// **What a split by an axis leaves by is made of, for these actions, in one statement** — each
/// action's axis (`builtin_dimension_id`) and every value of it, closed ones too, by `order_key`.
/// A split's ways out are the axis's values' names in that order (`ops::automation_builtin_split`), so
/// two equal readings leave by the same ways out. An action that is gone gives no row.
///
/// One statement whatever the number of actions, values or ways out: what a kept definition is checked
/// against each time a run reads it (`ops::automation_run::run_defs`).
pub fn split_axes_standing(conn: &Connection, actions: &[i64]) -> Result<Vec<SplitAxisValue>> {
    if actions.is_empty() {
        return Ok(Vec::new());
    }
    let marks = vec!["?"; actions.len()].join(", ");
    let sql = format!(
        "SELECT a.id, a.builtin_dimension_id, v.id, v.name, v.order_key \
         FROM automation_action a LEFT JOIN dimension_value v ON v.dimension_id = a.builtin_dimension_id \
         WHERE a.id IN ({marks}) ORDER BY a.id, v.order_key, v.id"
    );
    let mut stmt = conn.prepare(&sql).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(actions), |r| {
            let value = match r.get::<_, Option<i64>>(2)? {
                Some(id) => Some((id, r.get(3)?, r.get(4)?)),
                None => None,
            };
            Ok((r.get(0)?, r.get(1)?, value))
        })
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// The `automation` record with this id, with its triggers and the classification its failed round's
/// task is filed with.
pub fn automation(conn: &Connection, id: i64) -> Result<Option<crate::model::Automation>> {
    let Some(mut automation) = super::hydrate::row_by_id(conn, "automation", id, super::hydrate::automation_row)? else {
        return Ok(None);
    };
    automation.failure_values = automation_failure_values_of(conn, id)?;
    automation.triggers = automation_triggers_of(conn, id)?;
    Ok(Some(automation))
}

/// The classification one automation's failed round's task is filed with, in the order it was written.
pub fn automation_failure_values_of(
    conn: &Connection,
    automation_id: i64,
) -> Result<Vec<crate::model::AutomationFailureValue>> {
    const V: col::automation_failure_value::Cols = col::automation_failure_value::ALL;
    automation_rows(
        conn,
        V.table,
        &Pred::eq(V.automation_id, automation_id),
        &[Sort::by(V.id)],
        super::hydrate::automation_failure_value_row,
    )
}

/// The rows of the classification failed rounds are filed with that name this value, ascending — what
/// has to move or go before the value does.
pub fn automation_failure_value_ids_of_value(conn: &Connection, value_id: i64) -> Result<Vec<i64>> {
    const V: col::automation_failure_value::Cols = col::automation_failure_value::ALL;
    select_ids(conn, V.id, Some(&Pred::eq(V.value_id, value_id)))
}

/// The row of the classification failed rounds are filed with that has this id.
pub fn automation_failure_value(
    conn: &Connection,
    id: i64,
) -> Result<Option<crate::model::AutomationFailureValue>> {
    super::hydrate::row_by_id(conn, "automation_failure_value", id, super::hydrate::automation_failure_value_row)
}

/// The `automation_trigger` record with this id, with the classification of the task it files.
pub fn automation_trigger(conn: &Connection, id: i64) -> Result<Option<crate::model::AutomationTrigger>> {
    let Some(mut trigger) =
        super::hydrate::row_by_id(conn, "automation_trigger", id, super::hydrate::automation_trigger_row)?
    else {
        return Ok(None);
    };
    trigger.values = automation_trigger_values_of(conn, id)?;
    Ok(Some(trigger))
}

/// The triggers of one automation, in the order they are written in, each with the classification of
/// the task it files.
pub fn automation_triggers_of(conn: &Connection, automation_id: i64) -> Result<Vec<crate::model::AutomationTrigger>> {
    const T: col::automation_trigger::Cols = col::automation_trigger::ALL;
    let mut triggers = automation_rows(
        conn,
        T.table,
        &Pred::eq(T.automation_id, automation_id),
        &[Sort::by(T.order_key), Sort::by(T.id)],
        super::hydrate::automation_trigger_row,
    )?;
    for trigger in &mut triggers {
        trigger.values = automation_trigger_values_of(conn, trigger.id)?;
    }
    Ok(triggers)
}

/// The classification of the task one trigger files, in the order it was written.
pub fn automation_trigger_values_of(
    conn: &Connection,
    trigger_id: i64,
) -> Result<Vec<crate::model::AutomationTriggerValue>> {
    const V: col::automation_trigger_value::Cols = col::automation_trigger_value::ALL;
    automation_rows(
        conn,
        V.table,
        &Pred::eq(V.trigger_id, trigger_id),
        &[Sort::by(V.id)],
        super::hydrate::automation_trigger_value_row,
    )
}

/// The rows of the classification triggers file their tasks with that name this value, ascending — what
/// has to move or go before the value does.
pub fn automation_trigger_value_ids_of_value(conn: &Connection, value_id: i64) -> Result<Vec<i64>> {
    const V: col::automation_trigger_value::Cols = col::automation_trigger_value::ALL;
    select_ids(conn, V.id, Some(&Pred::eq(V.value_id, value_id)))
}

/// The row of the classification a trigger files its task with that has this id.
pub fn automation_trigger_value(
    conn: &Connection,
    id: i64,
) -> Result<Option<crate::model::AutomationTriggerValue>> {
    super::hydrate::row_by_id(conn, "automation_trigger_value", id, super::hydrate::automation_trigger_value_row)
}

/// The triggers whose task is worked under this role, or whose condition counts the tasks worked under
/// it, ascending — what has to let go of it before the role goes, both keys being `RESTRICT`.
pub fn automation_trigger_ids_with_role(conn: &Connection, role_id: i64) -> Result<Vec<i64>> {
    const T: col::automation_trigger::Cols = col::automation_trigger::ALL;
    select_ids(conn, T.id, Some(&Pred::eq(T.role_id, role_id).or(Pred::eq(T.condition_role_id, role_id))))
}

/// The `automation_placement` record with this id.
pub fn automation_placement(
    conn: &Connection,
    id: i64,
) -> Result<Option<crate::model::AutomationPlacement>> {
    super::hydrate::row_by_id(conn, "automation_placement", id, super::hydrate::automation_placement_row)
}

/// The `automation_action_step` record with this id.
pub fn automation_action_step(
    conn: &Connection,
    id: i64,
) -> Result<Option<crate::model::AutomationStep>> {
    super::hydrate::row_by_id(
        conn,
        "automation_action_step",
        id,
        super::hydrate::automation_action_step_row,
    )
}

/// The `automation_cfg` record with this id.
pub fn automation_cfg(conn: &Connection, id: i64) -> Result<Option<crate::model::AutomationCfg>> {
    super::hydrate::row_by_id(conn, "automation_cfg", id, super::hydrate::automation_cfg_row)
}

/// The `automation_exit` record with this id.
pub fn automation_exit(conn: &Connection, id: i64) -> Result<Option<crate::model::AutomationExit>> {
    super::hydrate::row_by_id(conn, "automation_exit", id, super::hydrate::automation_exit_row)
}

/// The `automation_port` record with this id.
pub fn automation_port(conn: &Connection, id: i64) -> Result<Option<crate::model::AutomationPort>> {
    super::hydrate::row_by_id(conn, "automation_port", id, super::hydrate::automation_port_row)
}

/// The `automation_edge` record with this id.
pub fn automation_edge(conn: &Connection, id: i64) -> Result<Option<crate::model::AutomationEdge>> {
    super::hydrate::row_by_id(conn, "automation_edge", id, super::hydrate::automation_edge_row)
}

/// The `automation_wire` record with this id.
pub fn automation_wire(conn: &Connection, id: i64) -> Result<Option<crate::model::AutomationWire>> {
    super::hydrate::row_by_id(conn, "automation_wire", id, super::hydrate::automation_wire_row)
}

/// Live automation siblings within one project — the `order_key` placement read.
pub fn automation_siblings(
    conn: &Connection,
    project_id: i64,
    exclude: Option<i64>,
) -> Result<Vec<(i64, String)>> {
    const A: col::automation::Cols = col::automation::ALL;
    order_siblings(conn, A.id, A.order_key, Some(Pred::eq(A.project_id, project_id)), exclude)
}

/// Live library siblings within one reach — one project's library, or the device's own (`None`).
pub fn automation_action_siblings(
    conn: &Connection,
    project_id: Option<i64>,
    exclude: Option<i64>,
) -> Result<Vec<(i64, String)>> {
    const A: col::automation_action::Cols = col::automation_action::ALL;
    let scope = match project_id {
        Some(p) => Pred::eq(A.project_id, p),
        None => Pred::is_null(A.project_id),
    };
    order_siblings(conn, A.id, A.order_key, Some(scope), exclude)
}

/// Live step siblings within one library action.
pub fn automation_action_step_siblings(
    conn: &Connection,
    action_id: i64,
    exclude: Option<i64>,
) -> Result<Vec<(i64, String)>> {
    const S: col::automation_action_step::Cols = col::automation_action_step::ALL;
    order_siblings(conn, S.id, S.order_key, Some(Pred::eq(S.action_id, action_id)), exclude)
}

/// Live placement siblings within one automation.
pub fn automation_placement_siblings(
    conn: &Connection,
    automation_id: i64,
    exclude: Option<i64>,
) -> Result<Vec<(i64, String)>> {
    const P: col::automation_placement::Cols = col::automation_placement::ALL;
    order_siblings(conn, P.id, P.order_key, Some(Pred::eq(P.automation_id, automation_id)), exclude)
}

/// Live edge siblings within one picture.
pub fn automation_edge_siblings(
    conn: &Connection,
    owner_kind: crate::model::AutomationPictureOwner,
    owner_id: i64,
    exclude: Option<i64>,
) -> Result<Vec<(i64, String)>> {
    const E: col::automation_edge::Cols = col::automation_edge::ALL;
    let scope = Pred::eq(E.owner_kind, owner_kind.as_str()).and(Pred::eq(E.owner_id, owner_id));
    order_siblings(conn, E.id, E.order_key, Some(scope), exclude)
}

/// Live way-out siblings on one owner (a step or a library action).
pub fn automation_exit_siblings(
    conn: &Connection,
    owner_kind: crate::model::AutomationOwner,
    owner_id: i64,
    exclude: Option<i64>,
) -> Result<Vec<(i64, String)>> {
    const X: col::automation_exit::Cols = col::automation_exit::ALL;
    let scope = Pred::eq(X.owner_kind, owner_kind.as_str()).and(Pred::eq(X.owner_id, owner_id));
    order_siblings(conn, X.id, X.order_key, Some(scope), exclude)
}

/// Live port siblings on one owner, facing one way.
pub fn automation_port_siblings(
    conn: &Connection,
    owner_kind: crate::model::AutomationPortOwner,
    owner_id: i64,
    direction: crate::model::AutomationPortDirection,
    exclude: Option<i64>,
) -> Result<Vec<(i64, String)>> {
    const P: col::automation_port::Cols = col::automation_port::ALL;
    let scope = Pred::eq(P.owner_kind, owner_kind.as_str())
        .and(Pred::eq(P.owner_id, owner_id))
        .and(Pred::eq(P.direction, direction.as_str()));
    order_siblings(conn, P.id, P.order_key, Some(scope), exclude)
}

/// Live settings siblings on one owner.
pub fn automation_cfg_siblings(
    conn: &Connection,
    owner_kind: crate::model::AutomationCfgOwner,
    owner_id: i64,
    exclude: Option<i64>,
) -> Result<Vec<(i64, String)>> {
    const C: col::automation_cfg::Cols = col::automation_cfg::ALL;
    let scope = Pred::eq(C.owner_kind, owner_kind.as_str()).and(Pred::eq(C.owner_id, owner_id));
    order_siblings(conn, C.id, C.order_key, Some(scope), exclude)
}

/// The ways out one owner declares, in display order. The error one
/// ([`crate::model::ERROR_EXIT`]) is among them: it is a row like any other, and only its name is fixed.
pub fn automation_exits_of(
    conn: &Connection,
    owner_kind: crate::model::AutomationOwner,
    owner_id: i64,
) -> Result<Vec<crate::model::AutomationExit>> {
    const X: col::automation_exit::Cols = col::automation_exit::ALL;
    let pred = Pred::eq(X.owner_kind, owner_kind.as_str()).and(Pred::eq(X.owner_id, owner_id));
    automation_rows(
        conn,
        X.table,
        &pred,
        &[Sort::by(X.order_key), Sort::by(X.id)],
        super::hydrate::automation_exit_row,
    )
}

/// One owner's way out under this name — `None` for [`crate::model::DONE_EXIT`]. Names are unique
/// within an owner, so this answers at most one row.
pub fn automation_exit_by_name(
    conn: &Connection,
    owner_kind: crate::model::AutomationOwner,
    owner_id: i64,
    name: Option<&str>,
) -> Result<Option<crate::model::AutomationExit>> {
    const X: col::automation_exit::Cols = col::automation_exit::ALL;
    let pred = Pred::eq(X.owner_kind, owner_kind.as_str())
        .and(Pred::eq(X.owner_id, owner_id))
        .and(named_or_done(X.name, name));
    Ok(automation_rows(conn, X.table, &pred, &[Sort::by(X.id)], super::hydrate::automation_exit_row)?
        .into_iter()
        .next())
}

/// The ports one owner declares in one direction, in display order.
pub fn automation_ports_of(
    conn: &Connection,
    owner_kind: crate::model::AutomationPortOwner,
    owner_id: i64,
    direction: crate::model::AutomationPortDirection,
) -> Result<Vec<crate::model::AutomationPort>> {
    const P: col::automation_port::Cols = col::automation_port::ALL;
    let pred = Pred::eq(P.owner_kind, owner_kind.as_str())
        .and(Pred::eq(P.owner_id, owner_id))
        .and(Pred::eq(P.direction, direction.as_str()));
    automation_rows(
        conn,
        P.table,
        &pred,
        &[Sort::by(P.order_key), Sort::by(P.id)],
        super::hydrate::automation_port_row,
    )
}

/// **The ports of several owners of one kind**, in one direction — each owner's in display order, the
/// owners in the order given. One statement however many owners there are: an action's ways out are
/// read this way, and a split by an axis has one for each of the axis's values.
pub fn automation_ports_of_owners(
    conn: &Connection,
    owner_kind: crate::model::AutomationPortOwner,
    owner_ids: &[i64],
    direction: crate::model::AutomationPortDirection,
) -> Result<Vec<crate::model::AutomationPort>> {
    if owner_ids.is_empty() {
        return Ok(Vec::new());
    }
    const P: col::automation_port::Cols = col::automation_port::ALL;
    let pred = Pred::eq(P.owner_kind, owner_kind.as_str())
        .and(Pred::is_in(P.owner_id, owner_ids.iter().copied()))
        .and(Pred::eq(P.direction, direction.as_str()));
    let ports = automation_rows(
        conn,
        P.table,
        &pred,
        &[Sort::by(P.order_key), Sort::by(P.id)],
        super::hydrate::automation_port_row,
    )?;
    Ok(owner_ids.iter().flat_map(|&owner| ports.iter().filter(move |p| p.owner_id == owner).cloned()).collect())
}

/// One owner's port of this name, facing this way.
pub fn automation_port_by_name(
    conn: &Connection,
    owner_kind: crate::model::AutomationPortOwner,
    owner_id: i64,
    direction: crate::model::AutomationPortDirection,
    name: &str,
) -> Result<Option<crate::model::AutomationPort>> {
    const P: col::automation_port::Cols = col::automation_port::ALL;
    let pred = Pred::eq(P.owner_kind, owner_kind.as_str())
        .and(Pred::eq(P.owner_id, owner_id))
        .and(Pred::eq(P.direction, direction.as_str()))
        .and(Pred::eq(P.name, name));
    Ok(automation_rows(conn, P.table, &pred, &[Sort::by(P.id)], super::hydrate::automation_port_row)?
        .into_iter()
        .next())
}

/// The `automation_step_file` record with this id.
pub fn automation_step_file(conn: &Connection, id: i64) -> Result<Option<crate::model::AutomationStepFile>> {
    super::hydrate::row_by_id(conn, "automation_step_file", id, super::hydrate::automation_step_file_row)
}

/// The files one step is handed to read, in display order.
pub fn automation_step_files_of(
    conn: &Connection,
    step_id: i64,
) -> Result<Vec<crate::model::AutomationStepFile>> {
    const F: col::automation_step_file::Cols = col::automation_step_file::ALL;
    automation_rows(
        conn,
        F.table,
        &Pred::eq(F.step_id, step_id),
        &[Sort::by(F.order_key), Sort::by(F.id)],
        super::hydrate::automation_step_file_row,
    )
}

/// Live siblings among the files one step is handed to read.
pub fn automation_step_file_siblings(
    conn: &Connection,
    step_id: i64,
    exclude: Option<i64>,
) -> Result<Vec<(i64, String)>> {
    const F: col::automation_step_file::Cols = col::automation_step_file::ALL;
    order_siblings(conn, F.id, F.order_key, Some(Pred::eq(F.step_id, step_id)), exclude)
}

/// The `automation_step_mcp` record with this id.
pub fn automation_step_mcp(conn: &Connection, id: i64) -> Result<Option<crate::model::AutomationStepMcp>> {
    super::hydrate::row_by_id(conn, "automation_step_mcp", id, super::hydrate::automation_step_mcp_row)
}

/// The MCP servers one step is handed, in display order.
pub fn automation_step_mcps_of(conn: &Connection, step_id: i64) -> Result<Vec<crate::model::AutomationStepMcp>> {
    const M: col::automation_step_mcp::Cols = col::automation_step_mcp::ALL;
    automation_rows(
        conn,
        M.table,
        &Pred::eq(M.step_id, step_id),
        &[Sort::by(M.order_key), Sort::by(M.id)],
        super::hydrate::automation_step_mcp_row,
    )
}

/// Live siblings among the MCP servers one step is handed.
pub fn automation_step_mcp_siblings(
    conn: &Connection,
    step_id: i64,
    exclude: Option<i64>,
) -> Result<Vec<(i64, String)>> {
    const M: col::automation_step_mcp::Cols = col::automation_step_mcp::ALL;
    order_siblings(conn, M.id, M.order_key, Some(Pred::eq(M.step_id, step_id)), exclude)
}

/// The settings one owner carries, in display order.
pub fn automation_cfgs_of(
    conn: &Connection,
    owner_kind: crate::model::AutomationCfgOwner,
    owner_id: i64,
) -> Result<Vec<crate::model::AutomationCfg>> {
    const C: col::automation_cfg::Cols = col::automation_cfg::ALL;
    let pred = Pred::eq(C.owner_kind, owner_kind.as_str()).and(Pred::eq(C.owner_id, owner_id));
    automation_rows(
        conn,
        C.table,
        &pred,
        &[Sort::by(C.order_key), Sort::by(C.id)],
        super::hydrate::automation_cfg_row,
    )
}

/// One owner's setting under this name.
pub fn automation_cfg_by_name(
    conn: &Connection,
    owner_kind: crate::model::AutomationCfgOwner,
    owner_id: i64,
    name: &str,
) -> Result<Option<crate::model::AutomationCfg>> {
    const C: col::automation_cfg::Cols = col::automation_cfg::ALL;
    let pred = Pred::eq(C.owner_kind, owner_kind.as_str())
        .and(Pred::eq(C.owner_id, owner_id))
        .and(Pred::eq(C.name, name));
    Ok(automation_rows(conn, C.table, &pred, &[Sort::by(C.id)], super::hydrate::automation_cfg_row)?
        .into_iter()
        .next())
}

/// Who carries one step out at one placement, or `None` where nobody has been chosen there yet.
pub fn automation_placement_step_for(
    conn: &Connection,
    placement_id: i64,
    step_id: i64,
) -> Result<Option<crate::model::AutomationPlacementStep>> {
    const C: col::automation_placement_step::Cols = col::automation_placement_step::ALL;
    let pred = Pred::eq(C.placement_id, placement_id).and(Pred::eq(C.step_id, step_id));
    Ok(automation_rows(
        conn,
        C.table,
        &pred,
        &[Sort::by(C.id)],
        super::hydrate::automation_placement_step_row,
    )?
    .into_iter()
    .next())
}

/// Every choice of who carries a step out that was made at one placement, in the order they were made.
pub fn automation_placement_steps_of(
    conn: &Connection,
    placement_id: i64,
) -> Result<Vec<crate::model::AutomationPlacementStep>> {
    const C: col::automation_placement_step::Cols = col::automation_placement_step::ALL;
    automation_rows(
        conn,
        C.table,
        &Pred::eq(C.placement_id, placement_id),
        &[Sort::by(C.id)],
        super::hydrate::automation_placement_step_row,
    )
}

/// What is set to happen after one box leaves through one way out. At most one row: a way out decides
/// one thing.
pub fn automation_edge_for_exit(
    conn: &Connection,
    owner_kind: crate::model::AutomationPictureOwner,
    from_id: i64,
    exit_id: i64,
) -> Result<Option<crate::model::AutomationEdge>> {
    const E: col::automation_edge::Cols = col::automation_edge::ALL;
    let pred = Pred::eq(E.owner_kind, owner_kind.as_str())
        .and(Pred::eq(E.from_id, from_id))
        .and(Pred::eq(E.exit_id, exit_id));
    Ok(automation_rows(conn, E.table, &pred, &[Sort::by(E.id)], super::hydrate::automation_edge_row)?
        .into_iter()
        .next())
}

/// The lines of one picture hanging on one way out — the edges that leave by it or return to it, and
/// the wires that carry what it hands on. What goes from that picture when the way out does: a line
/// keyed to a row that is gone decides nothing and carries nothing.
pub fn automation_line_ids_on_exit(
    conn: &Connection,
    owner_kind: crate::model::AutomationPictureOwner,
    exit_id: i64,
) -> Result<(Vec<i64>, Vec<i64>)> {
    const E: col::automation_edge::Cols = col::automation_edge::ALL;
    const W: col::automation_wire::Cols = col::automation_wire::ALL;
    let on = Pred::eq(E.owner_kind, owner_kind.as_str());
    let edges = select_ids(
        conn,
        E.id,
        Some(&on.and(Pred::eq(E.exit_id, exit_id).or(Pred::eq(E.exit_to_id, exit_id)))),
    )?;
    let wires = select_ids(
        conn,
        W.id,
        Some(&Pred::eq(W.owner_kind, owner_kind.as_str()).and(Pred::eq(W.from_exit_id, exit_id))),
    )?;
    Ok((edges, wires))
}

/// The edges leaving one box, in display order — what a picture is walked along.
pub fn automation_edges_from(
    conn: &Connection,
    owner_kind: crate::model::AutomationPictureOwner,
    from_id: i64,
) -> Result<Vec<crate::model::AutomationEdge>> {
    const E: col::automation_edge::Cols = col::automation_edge::ALL;
    let pred = Pred::eq(E.owner_kind, owner_kind.as_str()).and(Pred::eq(E.from_id, from_id));
    automation_rows(
        conn,
        E.table,
        &pred,
        &[Sort::by(E.order_key), Sort::by(E.id)],
        super::hydrate::automation_edge_row,
    )
}

/// Every edge of one picture, in display order.
pub fn automation_edges_of(
    conn: &Connection,
    owner_kind: crate::model::AutomationPictureOwner,
    owner_id: i64,
) -> Result<Vec<crate::model::AutomationEdge>> {
    const E: col::automation_edge::Cols = col::automation_edge::ALL;
    let pred = Pred::eq(E.owner_kind, owner_kind.as_str()).and(Pred::eq(E.owner_id, owner_id));
    automation_rows(
        conn,
        E.table,
        &pred,
        &[Sort::by(E.order_key), Sort::by(E.id)],
        super::hydrate::automation_edge_row,
    )
}

/// Every wire of one picture, oldest first.
pub fn automation_wires_of(
    conn: &Connection,
    owner_kind: crate::model::AutomationPictureOwner,
    owner_id: i64,
) -> Result<Vec<crate::model::AutomationWire>> {
    const W: col::automation_wire::Cols = col::automation_wire::ALL;
    let pred = Pred::eq(W.owner_kind, owner_kind.as_str()).and(Pred::eq(W.owner_id, owner_id));
    automation_rows(conn, W.table, &pred, &[Sort::by(W.id)], super::hydrate::automation_wire_row)
}

/// The wire drawn between exactly these two ends, if one is drawn — what a second `wire add` for the
/// same pair reads to find itself already there.
pub fn automation_wire_between(
    conn: &Connection,
    owner_kind: crate::model::AutomationPictureOwner,
    from_id: i64,
    from_exit_id: Option<i64>,
    from_port_id: i64,
    to_id: i64,
    to_port_id: i64,
) -> Result<Option<crate::model::AutomationWire>> {
    const W: col::automation_wire::Cols = col::automation_wire::ALL;
    let exit = match from_exit_id {
        Some(id) => Pred::eq(W.from_exit_id, id),
        None => Pred::is_null(W.from_exit_id),
    };
    let pred = Pred::eq(W.owner_kind, owner_kind.as_str())
        .and(Pred::eq(W.from_id, from_id))
        .and(exit)
        .and(Pred::eq(W.from_port_id, from_port_id))
        .and(Pred::eq(W.to_id, to_id))
        .and(Pred::eq(W.to_port_id, to_port_id));
    Ok(automation_rows(conn, W.table, &pred, &[Sort::by(W.id)], super::hydrate::automation_wire_row)?
        .into_iter()
        .next())
}

/// The steps of one library action, in display order — what the launch check walks and what a
/// run's steps are assembled from.
pub fn automation_action_steps_of(
    conn: &Connection,
    action_id: i64,
) -> Result<Vec<crate::model::AutomationStep>> {
    const S: col::automation_action_step::Cols = col::automation_action_step::ALL;
    automation_rows(
        conn,
        S.table,
        &Pred::eq(S.action_id, action_id),
        &[Sort::by(S.order_key), Sort::by(S.id)],
        super::hydrate::automation_action_step_row,
    )
}

/// The placements of one automation, in display order.
pub fn automation_placements_of(
    conn: &Connection,
    automation_id: i64,
) -> Result<Vec<crate::model::AutomationPlacement>> {
    const P: col::automation_placement::Cols = col::automation_placement::ALL;
    automation_rows(
        conn,
        P.table,
        &Pred::eq(P.automation_id, automation_id),
        &[Sort::by(P.order_key), Sort::by(P.id)],
        super::hydrate::automation_placement_row,
    )
}

/// The `automation_role` record with this id.
pub fn automation_role(conn: &Connection, id: i64) -> Result<Option<crate::model::AutomationRole>> {
    super::hydrate::row_by_id(conn, "automation_role", id, super::hydrate::automation_role_row)
}

/// The roles defined in one automation, in the order they are defined in.
pub fn automation_roles_of(conn: &Connection, automation_id: i64) -> Result<Vec<crate::model::AutomationRole>> {
    const R: col::automation_role::Cols = col::automation_role::ALL;
    automation_rows(
        conn,
        R.table,
        &Pred::eq(R.automation_id, automation_id),
        &[Sort::by(R.order_key), Sort::by(R.id)],
        super::hydrate::automation_role_row,
    )
}

/// The tasks worked under this role, ascending — what has to let go of it before the role goes, the key
/// being `RESTRICT`.
pub fn task_ids_with_role(conn: &Connection, role_id: i64) -> Result<Vec<i64>> {
    const T: col::task::Cols = col::task::ALL;
    let mut sel = Select::new();
    let id = sel.col(T.id);
    let mut sql = Sql::from(&sel, T.table);
    sql.push_where(Some(&Pred::eq(T.role_id, role_id))).order_by([Sort::by(T.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| id.get(r))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<i64>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// Live role siblings within one automation.
pub fn automation_role_siblings(
    conn: &Connection,
    automation_id: i64,
    exclude: Option<i64>,
) -> Result<Vec<(i64, String)>> {
    const R: col::automation_role::Cols = col::automation_role::ALL;
    order_siblings(conn, R.id, R.order_key, Some(Pred::eq(R.automation_id, automation_id)), exclude)
}

/// Every wire feeding one box's input — usually one, and more than one where the same input is fed
/// from two ways out that cannot both be taken.
pub fn automation_wires_to_port(
    conn: &Connection,
    owner_kind: crate::model::AutomationPictureOwner,
    to_id: i64,
    to_port_id: i64,
) -> Result<Vec<crate::model::AutomationWire>> {
    const W: col::automation_wire::Cols = col::automation_wire::ALL;
    let pred = Pred::eq(W.owner_kind, owner_kind.as_str())
        .and(Pred::eq(W.to_id, to_id))
        .and(Pred::eq(W.to_port_id, to_port_id));
    automation_rows(conn, W.table, &pred, &[Sort::by(W.id)], super::hydrate::automation_wire_row)
}

/// Every wire of one picture keyed to one port at either end — what goes from that picture when the
/// port does, since a wire from or into a port that is gone carries nothing.
pub fn automation_wire_ids_naming_port(
    conn: &Connection,
    owner_kind: crate::model::AutomationPictureOwner,
    port_id: i64,
) -> Result<Vec<i64>> {
    const W: col::automation_wire::Cols = col::automation_wire::ALL;
    let pred = Pred::eq(W.owner_kind, owner_kind.as_str())
        .and(Pred::eq(W.from_port_id, port_id).or(Pred::eq(W.to_port_id, port_id)));
    select_ids(conn, W.id, Some(&pred))
}

/// The steps of one library action, oldest key first — the subtree a delete walks.
pub fn automation_action_step_ids(conn: &Connection, action_id: i64) -> Result<Vec<i64>> {
    const S: col::automation_action_step::Cols = col::automation_action_step::ALL;
    select_ids(conn, S.id, Some(&Pred::eq(S.action_id, action_id)))
}

/// The newest saved version of one action, or `None` for an action nobody has saved — what a placement
/// put down on it stands on.
pub fn automation_action_version_latest(
    conn: &Connection,
    action_id: i64,
) -> Result<Option<crate::model::AutomationActionVersion>> {
    const V: col::automation_action_version::Cols = col::automation_action_version::ALL;
    Ok(automation_rows(
        conn,
        V.table,
        &Pred::eq(V.action_id, action_id),
        &[Sort::by(V.version).desc()],
        super::hydrate::automation_action_version_row,
    )?
    .into_iter()
    .next())
}

/// One saved version of one action by its number, or `None` where the action has no such version.
pub fn automation_action_version(
    conn: &Connection,
    action_id: i64,
    version: i64,
) -> Result<Option<crate::model::AutomationActionVersion>> {
    const V: col::automation_action_version::Cols = col::automation_action_version::ALL;
    Ok(automation_rows(
        conn,
        V.table,
        &Pred::eq(V.action_id, action_id).and(Pred::eq(V.version, version)),
        &[Sort::by(V.id)],
        super::hydrate::automation_action_version_row,
    )?
    .into_iter()
    .next())
}

/// The saved versions of one action — what goes when the action does.
pub fn automation_action_version_ids(conn: &Connection, action_id: i64) -> Result<Vec<i64>> {
    const V: col::automation_action_version::Cols = col::automation_action_version::ALL;
    select_ids(conn, V.id, Some(&Pred::eq(V.action_id, action_id)))
}

/// The newest saved version of one automation, or `None` for one nobody has saved — what a run is
/// pointed at. One row is read, however many versions are kept (`AMB-D-1282`): a version carries the
/// whole definition, and an automation saved often keeps many.
pub fn automation_version_latest(
    conn: &Connection,
    automation_id: i64,
) -> Result<Option<crate::model::AutomationVersion>> {
    const V: col::automation_version::Cols = col::automation_version::ALL;
    let mut sql =
        automation_rows_sql(V.table, &Pred::eq(V.automation_id, automation_id), &[Sort::by(V.version).desc()]);
    sql.limit(1);
    conn.query_row(sql.text(), rusqlite::params_from_iter(sql.params()), super::hydrate::automation_version_row)
        .optional()
        .map_err(StoreEngineError::from)
}

/// The number of the newest saved version of one automation, or `None` for one nobody has saved — for
/// a caller that asks only whether there is a newer version, or what the next number is, and has no use
/// for the definition the version carries.
pub fn automation_version_latest_number(conn: &Connection, automation_id: i64) -> Result<Option<i64>> {
    const V: col::automation_version::Cols = col::automation_version::ALL;
    let mut sel = Select::new();
    let slot = sel.col(V.version);
    let mut sql = Sql::from(&sel, V.table);
    sql.push_where(Some(&Pred::eq(V.automation_id, automation_id)))
        .order_by([Sort::by(V.version).desc()])
        .limit(1);
    conn.query_row(sql.text(), rusqlite::params_from_iter(sql.params()), |r| slot.get(r))
        .optional()
        .map_err(StoreEngineError::from)
}

/// **One saved version of one automation** — `version` counted within `automation_id`, or `None` where
/// no such version is kept. What a run reads to say which actions the version it goes by stands on.
pub fn automation_version_at(
    conn: &Connection,
    automation_id: i64,
    version: i64,
) -> Result<Option<crate::model::AutomationVersion>> {
    const V: col::automation_version::Cols = col::automation_version::ALL;
    Ok(automation_rows(
        conn,
        V.table,
        &Pred::eq(V.automation_id, automation_id).and(Pred::eq(V.version, version)),
        &[Sort::by(V.id)],
        super::hydrate::automation_version_row,
    )?
    .into_iter()
    .next())
}

/// The saved versions of one automation — what goes when the automation does.
pub fn automation_version_ids(conn: &Connection, automation_id: i64) -> Result<Vec<i64>> {
    const V: col::automation_version::Cols = col::automation_version::ALL;
    select_ids(conn, V.id, Some(&Pred::eq(V.automation_id, automation_id)))
}

/// The placements of one automation, oldest key first — the subtree a delete walks.
pub fn automation_placement_ids(conn: &Connection, automation_id: i64) -> Result<Vec<i64>> {
    const P: col::automation_placement::Cols = col::automation_placement::ALL;
    select_ids(conn, P.id, Some(&Pred::eq(P.automation_id, automation_id)))
}

/// The edges of one picture.
pub fn automation_edge_ids(
    conn: &Connection,
    owner_kind: crate::model::AutomationPictureOwner,
    owner_id: i64,
) -> Result<Vec<i64>> {
    const E: col::automation_edge::Cols = col::automation_edge::ALL;
    let pred = Pred::eq(E.owner_kind, owner_kind.as_str()).and(Pred::eq(E.owner_id, owner_id));
    select_ids(conn, E.id, Some(&pred))
}

/// The wires of one picture.
pub fn automation_wire_ids(
    conn: &Connection,
    owner_kind: crate::model::AutomationPictureOwner,
    owner_id: i64,
) -> Result<Vec<i64>> {
    const W: col::automation_wire::Cols = col::automation_wire::ALL;
    let pred = Pred::eq(W.owner_kind, owner_kind.as_str()).and(Pred::eq(W.owner_id, owner_id));
    select_ids(conn, W.id, Some(&pred))
}

/// The edges that name one box at either end — what goes when the box does, since an edge pointing at a
/// box that is gone is an edge that decides nothing.
pub fn automation_edge_ids_naming_box(
    conn: &Connection,
    owner_kind: crate::model::AutomationPictureOwner,
    box_id: i64,
) -> Result<Vec<i64>> {
    const E: col::automation_edge::Cols = col::automation_edge::ALL;
    let pred = Pred::eq(E.owner_kind, owner_kind.as_str())
        .and(Pred::eq(E.from_id, box_id).or(Pred::eq(E.to_id, box_id)));
    select_ids(conn, E.id, Some(&pred))
}

/// The wires that name one box at either end.
pub fn automation_wire_ids_naming_box(
    conn: &Connection,
    owner_kind: crate::model::AutomationPictureOwner,
    box_id: i64,
) -> Result<Vec<i64>> {
    const W: col::automation_wire::Cols = col::automation_wire::ALL;
    let pred = Pred::eq(W.owner_kind, owner_kind.as_str())
        .and(Pred::eq(W.from_id, box_id).or(Pred::eq(W.to_id, box_id)));
    select_ids(conn, W.id, Some(&pred))
}

/// The ways out one owner declares.
pub fn automation_exit_ids(
    conn: &Connection,
    owner_kind: crate::model::AutomationOwner,
    owner_id: i64,
) -> Result<Vec<i64>> {
    const X: col::automation_exit::Cols = col::automation_exit::ALL;
    let pred = Pred::eq(X.owner_kind, owner_kind.as_str()).and(Pred::eq(X.owner_id, owner_id));
    select_ids(conn, X.id, Some(&pred))
}

/// The ports one owner declares, both directions.
pub fn automation_port_ids(
    conn: &Connection,
    owner_kind: crate::model::AutomationPortOwner,
    owner_id: i64,
) -> Result<Vec<i64>> {
    const P: col::automation_port::Cols = col::automation_port::ALL;
    let pred = Pred::eq(P.owner_kind, owner_kind.as_str()).and(Pred::eq(P.owner_id, owner_id));
    select_ids(conn, P.id, Some(&pred))
}

/// The settings one owner carries.
pub fn automation_cfg_ids(
    conn: &Connection,
    owner_kind: crate::model::AutomationCfgOwner,
    owner_id: i64,
) -> Result<Vec<i64>> {
    const C: col::automation_cfg::Cols = col::automation_cfg::ALL;
    let pred = Pred::eq(C.owner_kind, owner_kind.as_str()).and(Pred::eq(C.owner_id, owner_id));
    select_ids(conn, C.id, Some(&pred))
}

/// The choices of who carries a step out made at one placement — what goes when the placement does.
pub fn automation_placement_step_ids(conn: &Connection, placement_id: i64) -> Result<Vec<i64>> {
    const C: col::automation_placement_step::Cols = col::automation_placement_step::ALL;
    select_ids(conn, C.id, Some(&Pred::eq(C.placement_id, placement_id)))
}

/// The placements of one library action — what a delete of the action is refused by, since the
/// placement would be left standing on nothing.
pub fn automation_placement_ids_using_action(conn: &Connection, action_id: i64) -> Result<Vec<i64>> {
    const P: col::automation_placement::Cols = col::automation_placement::ALL;
    select_ids(conn, P.id, Some(&Pred::eq(P.action_id, action_id)))
}

/// The runs one automation has behind it. A definition with a run is not deleted until it is archived,
/// and then goes with them: the run reads its own copy of the steps, but the row it was launched from is
/// what it is filed under.
pub fn automation_run_ids(conn: &Connection, automation_id: i64) -> Result<Vec<i64>> {
    const R: col::automation_run::Cols = col::automation_run::ALL;
    select_ids(conn, R.id, Some(&Pred::eq(R.automation_id, automation_id)))
}

/// **How much of a run's record one automation has behind it** — its runs, and the rounds they went
/// (one per task a run took, [`crate::model::AutomationRunTask`]). Deleting an archived automation takes
/// all of them with it, and this is what its confirmation counts.
pub fn automation_history(conn: &Connection, automation_id: i64) -> Result<crate::model::AutomationHistory> {
    let runs = automation_run_ids(conn, automation_id)?;
    let mut rounds = 0;
    for run in &runs {
        rounds += automation_run_task_ids(conn, *run)?.len();
    }
    Ok(crate::model::AutomationHistory { runs: runs.len(), rounds })
}

/// The runs of one automation that are still going — `running` or `paused`. A paused run can be picked
/// up again, so the definition it launched from is as much in use as a running one's (`AMB-D-961`). The
/// same runs are what the most that go at once counts, in every role (`AMB-D-1145`).
pub fn automation_run_ids_under_way(conn: &Connection, automation_id: i64) -> Result<Vec<i64>> {
    use crate::model::AutomationRunStatus as S;
    const R: col::automation_run::Cols = col::automation_run::ALL;
    let pred = Pred::eq(R.automation_id, automation_id)
        .and(Pred::is_in(R.status, [S::Running.as_str(), S::Paused.as_str()]));
    select_ids(conn, R.id, Some(&pred))
}

/// **The runs still going in every automation** — `running` or `paused`, across every project. What a
/// delete of a library action reads: an action can be placed in another project's automation, and a
/// run still going reads the version it goes by (`AMB-D-1219`).
pub fn automation_run_ids_under_way_everywhere(conn: &Connection) -> Result<Vec<i64>> {
    use crate::model::AutomationRunStatus as S;
    const R: col::automation_run::Cols = col::automation_run::ALL;
    let pred = Pred::is_in(R.status, [S::Running.as_str(), S::Paused.as_str()]);
    select_ids(conn, R.id, Some(&pred))
}

/// **The runs of one role past the newest `keep`**, oldest first — those of `automation_id` bound to
/// `role_id`, or, for `None`, those bound to no role (a run whose role was deleted). What the cap on how
/// many runs a role keeps reads (`ops::automation`'s `let_old_runs_go`).
pub fn automation_runs_past(
    conn: &Connection,
    automation_id: i64,
    role_id: Option<i64>,
    keep: usize,
) -> Result<Vec<crate::model::AutomationRun>> {
    const R: col::automation_run::Cols = col::automation_run::ALL;
    let in_role = match role_id {
        Some(role) => Pred::eq(R.role_id, role),
        None => Pred::is_null(R.role_id),
    };
    let pred = Pred::eq(R.automation_id, automation_id).and(in_role);
    let mut runs = automation_run_rows(conn, &pred, None, keep as i64)?;
    runs.reverse();
    Ok(runs)
}

/// **The runs that are over and still hold step executions**, oldest first — completed, failed or
/// canceled runs of every automation and role with a step execution, whether a round holds it or not.
/// What the let-go of finished runs' rounds reads (`ops::automation`'s
/// `let_finished_rounds_go`).
pub fn automation_runs_over_with_detail(conn: &Connection) -> Result<Vec<crate::model::AutomationRun>> {
    use crate::model::AutomationRunStatus as St;
    const R: col::automation_run::Cols = col::automation_run::ALL;
    const S: col::automation_run_step::Cols = col::automation_run_step::ALL;
    let with_detail = IdSet::of(S.table, S.run_id);
    let pred = Pred::is_in(R.status, [St::Completed.as_str(), St::Failed.as_str(), St::Canceled.as_str()])
        .and(Pred::is_not_null(R.ended_at))
        .and(Pred::is_in_any(R.id, [with_detail]));
    let mut runs = automation_run_rows(conn, &pred, None, 0)?;
    runs.reverse();
    Ok(runs)
}

/// [`automation_run_ids_under_way`], of the runs sitting in one role's seats — those bound to `role_id`
/// ([`crate::model::AutomationRun::role_id`]). A run bound to no role is in none of them.
pub fn automation_run_ids_under_way_as(conn: &Connection, automation_id: i64, role_id: i64) -> Result<Vec<i64>> {
    use crate::model::AutomationRunStatus as S;
    const R: col::automation_run::Cols = col::automation_run::ALL;
    let pred = Pred::eq(R.automation_id, automation_id)
        .and(Pred::eq(R.role_id, role_id))
        .and(Pred::is_in(R.status, [S::Running.as_str(), S::Paused.as_str()]));
    select_ids(conn, R.id, Some(&pred))
}

/// [`automation_run_ids_under_way_as`], of every role of the automation at once: the runs by the role they
/// are bound to. A role with none under way is not among them, and neither is a run bound to no role.
pub fn automation_run_ids_under_way_by_role(conn: &Connection, automation_id: i64) -> Result<HashMap<i64, Vec<i64>>> {
    use crate::model::AutomationRunStatus as S;
    const R: col::automation_run::Cols = col::automation_run::ALL;
    let pred = Pred::eq(R.automation_id, automation_id)
        .and(Pred::is_in(R.status, [S::Running.as_str(), S::Paused.as_str()]));
    let mut sel = Select::new();
    let (id, role) = (sel.col(R.id), sel.col(R.role_id));
    let mut sql = Sql::from(&sel, R.table);
    sql.push_where(Some(&pred)).order_by([Sort::by(R.id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let mut rows = stmt.query(rusqlite::params_from_iter(sql.params())).map_err(StoreEngineError::from)?;
    let mut found: HashMap<i64, Vec<i64>> = HashMap::new();
    while let Some(r) = rows.next().map_err(StoreEngineError::from)? {
        if let Some(role) = role.get(r)? {
            found.entry(role).or_default().push(id.get(r)?);
        }
    }
    Ok(found)
}

/// [`automation_run_ids_under_way_as`], of the runs a trigger started there with the key `key` before
/// v169 ([`crate::model::AutomationRun::start_key`], `AMB-D-1137`). A run started with no key is never
/// among them; a run started since holds its key on the pending start its round took
/// ([`automation_pending_start_ids_with_key`]).
pub fn automation_run_ids_under_way_with_key(
    conn: &Connection,
    automation_id: i64,
    role_id: i64,
    key: &str,
) -> Result<Vec<i64>> {
    use crate::model::AutomationRunStatus as S;
    const R: col::automation_run::Cols = col::automation_run::ALL;
    let pred = Pred::eq(R.automation_id, automation_id)
        .and(Pred::eq(R.role_id, role_id))
        .and(Pred::eq(R.start_key, key))
        .and(Pred::is_in(R.status, [S::Running.as_str(), S::Paused.as_str()]));
    select_ids(conn, R.id, Some(&pred))
}

/// **The automations a trigger may start a run of** — every one carrying a trigger that is enabled and
/// not archived, not stopped and not kept for export only, across projects, oldest first, each with all
/// its triggers. A trigger is asked by the app's look, and that look is this machine's, not one
/// project's.
pub fn automations_triggered(conn: &Connection) -> Result<Vec<crate::model::Automation>> {
    let mut found = Vec::new();
    for id in automation_ids_with_triggers(conn, true)? {
        let Some(automation) = automation(conn, id)? else { continue };
        if !automation.archived && !automation.stopped && !automation.export_only {
            found.push(automation);
        }
    }
    Ok(found)
}

/// **The automations carrying a trigger, on or off** (`AMB-D-1275`) — of every project where
/// `project_id` is `None`, of that one alone otherwise, each with all its triggers, archived ones left
/// out. A stopped one and one kept for export only are among them: their triggers are listed, held back.
/// Oldest first; the list of triggers puts them in its own order.
pub fn automations_with_triggers(
    conn: &Connection,
    project_id: Option<i64>,
) -> Result<Vec<crate::model::Automation>> {
    let mut found = Vec::new();
    for id in automation_ids_with_triggers(conn, false)? {
        let Some(automation) = automation(conn, id)? else { continue };
        if !automation.archived && project_id.is_none_or(|p| p == automation.project_id) {
            found.push(automation);
        }
    }
    Ok(found)
}

/// The ids of the automations carrying a trigger — an enabled one where `enabled_only` — ascending,
/// each once.
fn automation_ids_with_triggers(conn: &Connection, enabled_only: bool) -> Result<Vec<i64>> {
    const T: col::automation_trigger::Cols = col::automation_trigger::ALL;
    let mut sel = Select::new();
    let automation_id = sel.col(T.automation_id);
    let mut sql = Sql::from(&sel, T.table);
    let enabled = Pred::eq(T.enabled, true);
    sql.push_where(enabled_only.then_some(&enabled)).order_by([Sort::by(T.automation_id)]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let mut ids = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| automation_id.get(r))
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<i64>>>()
        .map_err(StoreEngineError::from)?;
    ids.dedup();
    Ok(ids)
}

/// The automations of one project, for the project delete's walk.
pub fn automation_ids_in_project(conn: &Connection, project_id: i64) -> Result<Vec<i64>> {
    const A: col::automation::Cols = col::automation::ALL;
    select_ids(conn, A.id, Some(&Pred::eq(A.project_id, project_id)))
}

/// The library actions of one project — the device's own (`project_id` NULL) are nobody's to sweep.
pub fn automation_action_ids_in_project(conn: &Connection, project_id: i64) -> Result<Vec<i64>> {
    const A: col::automation_action::Cols = col::automation_action::ALL;
    select_ids(conn, A.id, Some(&Pred::eq(A.project_id, project_id)))
}

// ───────────────────────── automation: what ran ─────────────────────────
//
// All five carry a model shape: the launch writes the first two, and opening a step writes the rest.
// Beside the reads the running of a run asks for, what is here is the walk a delete takes and the one
// column a reach check asks for, which answer ids and a project.

/// The `automation_run` record with this id.
pub fn automation_run(conn: &Connection, id: i64) -> Result<Option<crate::model::AutomationRun>> {
    super::hydrate::row_by_id(conn, "automation_run", id, super::hydrate::automation_run_row)
}

/// The `automation_launch` record with this id.
pub fn automation_launch(conn: &Connection, id: i64) -> Result<Option<crate::model::AutomationLaunch>> {
    super::hydrate::row_by_id(conn, "automation_launch", id, super::hydrate::automation_launch_row)
}

/// **The launch of one automation that has not ended** — running or paused — or `None` where there is
/// none. An automation has at most one; were there ever two, the newest is the one standing.
pub fn automation_launch_standing(
    conn: &Connection,
    automation_id: i64,
) -> Result<Option<crate::model::AutomationLaunch>> {
    use crate::model::AutomationLaunchStatus as S;
    const L: col::automation_launch::Cols = col::automation_launch::ALL;
    let pred = Pred::eq(L.automation_id, automation_id)
        .and(Pred::is_in(L.status, [S::Running.as_str(), S::Paused.as_str()]));
    let rows = automation_rows(conn, L.table, &pred, &[Sort::by(L.id).desc()], super::hydrate::automation_launch_row)?;
    Ok(rows.into_iter().next())
}

/// **The launches that are running**, across every project, oldest first — the ones the app's look
/// keeps topped up with runs ([`crate::ops::automation_run::top_up`]). A paused one starts no run, and
/// is left out.
pub fn automation_launches_running(conn: &Connection) -> Result<Vec<crate::model::AutomationLaunch>> {
    use crate::model::AutomationLaunchStatus as S;
    const L: col::automation_launch::Cols = col::automation_launch::ALL;
    let pred = Pred::eq(L.status, S::Running.as_str());
    automation_rows(conn, L.table, &pred, &[Sort::by(L.id)], super::hydrate::automation_launch_row)
}

/// **The launches that have not ended** — running or paused — across every project, oldest first: the
/// ones the workspace keeps a pane up for (`AMB-D-1154`). A paused launch can be picked up again, and a
/// launch waiting for a task has no run, so neither status nor runs leave one out here.
pub fn automation_launches_not_ended(conn: &Connection) -> Result<Vec<crate::model::AutomationLaunch>> {
    use crate::model::AutomationLaunchStatus as S;
    const L: col::automation_launch::Cols = col::automation_launch::ALL;
    let pred = Pred::is_in(L.status, [S::Running.as_str(), S::Paused.as_str()]);
    automation_rows(conn, L.table, &pred, &[Sort::by(L.id)], super::hydrate::automation_launch_row)
}

/// **The launches that have ended with no run left**, across every automation, oldest first — the ones
/// the let-go of old runs deletes once their runs have gone (`ops::automation`'s `let_old_runs_go_past`).
pub fn automation_launch_ids_ended_without_runs(conn: &Connection) -> Result<Vec<i64>> {
    use crate::model::AutomationLaunchStatus as S;
    const L: col::automation_launch::Cols = col::automation_launch::ALL;
    const R: col::automation_run::Cols = col::automation_run::ALL;
    // A NULL in the set would make `NOT IN` match nothing, so the runs launched by none are left out.
    let with_runs = IdSet::of(R.table, R.launch_id).filter(Pred::is_not_null(R.launch_id));
    let pred = Pred::eq(L.status, S::Ended.as_str()).and(!Pred::is_in_any(L.id, [with_runs]));
    select_ids(conn, L.id, Some(&pred))
}

/// **Every run one launch started**, oldest first, whatever it stands at now.
pub fn automation_launch_run_ids(conn: &Connection, launch_id: i64) -> Result<Vec<i64>> {
    const R: col::automation_run::Cols = col::automation_run::ALL;
    select_ids(conn, R.id, Some(&Pred::eq(R.launch_id, launch_id)))
}

/// **The runs of one launch that are still going** — `running` or `paused` — oldest first.
pub fn automation_launch_run_ids_under_way(conn: &Connection, launch_id: i64) -> Result<Vec<i64>> {
    use crate::model::AutomationRunStatus as S;
    const R: col::automation_run::Cols = col::automation_run::ALL;
    let pred = Pred::eq(R.launch_id, launch_id)
        .and(Pred::is_in(R.status, [S::Running.as_str(), S::Paused.as_str()]));
    select_ids(conn, R.id, Some(&pred))
}

/// The launches of one automation, for the automation delete's walk.
pub fn automation_launch_ids(conn: &Connection, automation_id: i64) -> Result<Vec<i64>> {
    const L: col::automation_launch::Cols = col::automation_launch::ALL;
    select_ids(conn, L.id, Some(&Pred::eq(L.automation_id, automation_id)))
}

/// The launches of one project, for the project delete's walk.
pub fn automation_launch_ids_in_project(conn: &Connection, project_id: i64) -> Result<Vec<i64>> {
    const L: col::automation_launch::Cols = col::automation_launch::ALL;
    select_ids(conn, L.id, Some(&Pred::eq(L.project_id, project_id)))
}

/// **Every hold of the triggers** ([`crate::model::AutomationTriggerHold`]), `id` ascending — the one of
/// every project and one for each project held, whether or not each still holds. The table holds one row
/// for every project at most and one a project, so it is read whole.
pub fn automation_trigger_holds(conn: &Connection) -> Result<Vec<crate::model::AutomationTriggerHold>> {
    super::hydrate::rows(conn, "automation_trigger_hold", super::hydrate::automation_trigger_hold_row)
}

/// The hold of the triggers of `project_id`, or of every project where it is `None` — whether or not it
/// still holds.
pub fn automation_trigger_hold_of(
    conn: &Connection,
    project_id: Option<i64>,
) -> Result<Option<crate::model::AutomationTriggerHold>> {
    Ok(automation_trigger_holds(conn)?.into_iter().find(|hold| hold.project_id == project_id))
}

/// The `automation_pending_start` record with this id.
pub fn automation_pending_start(
    conn: &Connection,
    id: i64,
) -> Result<Option<crate::model::AutomationPendingStart>> {
    super::hydrate::row_by_id(conn, "automation_pending_start", id, super::hydrate::automation_pending_start_row)
}

/// **The pending starts of these roles** ([`crate::model::AutomationPendingStart`]), read at once, the one
/// waiting longest first — `created_at`, then `id` (`AMB-D-1260`).
pub fn automation_pending_starts_of_roles(
    conn: &Connection,
    role_ids: &[i64],
) -> Result<Vec<crate::model::AutomationPendingStart>> {
    const P: col::automation_pending_start::Cols = col::automation_pending_start::ALL;
    if role_ids.is_empty() {
        return Ok(Vec::new());
    }
    automation_rows(
        conn,
        P.table,
        &Pred::is_in(P.role_id, role_ids.iter().copied()),
        &[Sort::by(P.created_at), Sort::by(P.id)],
        super::hydrate::automation_pending_start_row,
    )
}

/// **The pending starts the round of one run holds** ([`crate::model::AutomationPendingStart::run_id`]) —
/// the one it took, at most, oldest first.
pub fn automation_pending_starts_taken_by(
    conn: &Connection,
    run_id: i64,
) -> Result<Vec<crate::model::AutomationPendingStart>> {
    const P: col::automation_pending_start::Cols = col::automation_pending_start::ALL;
    automation_rows(
        conn,
        P.table,
        &Pred::eq(P.run_id, run_id),
        &[Sort::by(P.created_at), Sort::by(P.id)],
        super::hydrate::automation_pending_start_row,
    )
}

/// **The pending starts one trigger wrote that are left** — waiting, held by a round, or waiting for the
/// task a failed round was filed as (`AMB-D-1262`).
pub fn automation_pending_start_ids_of_trigger(conn: &Connection, trigger_id: i64) -> Result<Vec<i64>> {
    const P: col::automation_pending_start::Cols = col::automation_pending_start::ALL;
    select_ids(conn, P.id, Some(&Pred::eq(P.trigger_id, trigger_id)))
}

/// **The pending starts of one role with the key `key`** (`AMB-D-1261`) — waiting, or held by the round
/// of a run under way. One with no key is never among them.
pub fn automation_pending_start_ids_with_key(conn: &Connection, role_id: i64, key: &str) -> Result<Vec<i64>> {
    const P: col::automation_pending_start::Cols = col::automation_pending_start::ALL;
    select_ids(conn, P.id, Some(&Pred::eq(P.role_id, role_id).and(Pred::eq(P.key, key))))
}

/// The pending starts of one automation, whatever their role, for the automation delete's walk.
pub fn automation_pending_start_ids(conn: &Connection, automation_id: i64) -> Result<Vec<i64>> {
    const P: col::automation_pending_start::Cols = col::automation_pending_start::ALL;
    select_ids(conn, P.id, Some(&Pred::eq(P.automation_id, automation_id)))
}

/// The pending starts of one role, for the role delete's walk and for a role that comes to start by a
/// task.
pub fn automation_pending_start_ids_of_role(conn: &Connection, role_id: i64) -> Result<Vec<i64>> {
    const P: col::automation_pending_start::Cols = col::automation_pending_start::ALL;
    select_ids(conn, P.id, Some(&Pred::eq(P.role_id, role_id)))
}

/// **How many are in each role for one launch** ([`crate::model::AutomationLaunchRole`]), one row a
/// role, in the order they were written.
pub fn automation_launch_roles(
    conn: &Connection,
    launch_id: i64,
) -> Result<Vec<crate::model::AutomationLaunchRole>> {
    const L: col::automation_launch_role::Cols = col::automation_launch_role::ALL;
    automation_rows(
        conn,
        L.table,
        &Pred::eq(L.launch_id, launch_id),
        &[Sort::by(L.id)],
        super::hydrate::automation_launch_role_row,
    )
}

/// **The runs going right now** — the ones that are `running`, across every project.
///
/// It crosses projects because a terminal does: what a run holds is a terminal on this machine, and
/// this machine is not divided up per project.
pub fn automation_run_ids_running(conn: &Connection) -> Result<Vec<i64>> {
    const R: col::automation_run::Cols = col::automation_run::ALL;
    let pred = Pred::eq(R.status, crate::model::AutomationRunStatus::Running.as_str());
    select_ids(conn, R.id, Some(&pred))
}


/// **The runs a reader has to be able to see right now**, newest first — everything that is still
/// going, and every failure nobody has said they saw (`AMB-D-955`).
///
/// It crosses projects because a terminal does: what a run holds is a terminal on this machine, and
/// this machine is not divided up per project. The under-way runs come first, then the failures, and
/// neither is capped: a failure stays here until a person acknowledges it, because the task it handed
/// back is one nobody is carrying. What is over and needs nobody — completed, canceled, a failure
/// already seen — is [`automation_runs_history`].
pub fn automation_runs_live(conn: &Connection) -> Result<Vec<crate::model::AutomationRun>> {
    use crate::model::AutomationRunStatus as S;
    const R: col::automation_run::Cols = col::automation_run::ALL;
    let under_way = Pred::is_in(R.status, [S::Running.as_str(), S::Paused.as_str()]);
    let mut out = automation_run_rows(conn, &under_way, None, 0)?;
    let unseen = Pred::eq(R.status, S::Failed.as_str()).and(Pred::is_null(R.acknowledged_at));
    out.extend(automation_run_rows(conn, &unseen, None, 0)?);
    Ok(out)
}

/// **Which ending a history is narrowed to** — the three a run that is over and needs nobody can have.
/// `Failed` is a failure a person has acknowledged; one nobody has is still live
/// ([`automation_runs_live`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunOutcome {
    Completed,
    Failed,
    Canceled,
}

/// One page of the history, and how many runs the whole of it holds — what a pager says as
/// "21–40 of 115".
#[derive(Clone, Debug)]
pub struct RunHistoryPage {
    pub runs: Vec<crate::model::AutomationRun>,
    pub total: usize,
    /// **How many runs each ending holds**, whatever `only` narrowed the page to — completed, failed,
    /// canceled, counted over the same project. What a narrowing's chip says it would show.
    pub by_ending: RunEndings,
}

/// How many runs of the history ended each way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunEndings {
    pub completed: usize,
    pub failed: usize,
    pub canceled: usize,
}

/// **One page of the runs that are over and need nobody**, newest first — completed, canceled, and
/// failed ones a person has acknowledged (`AMB-D-955`).
///
/// It is read a page at a time because it only grows: a screen holds one page of it, never the whole.
/// `project` narrows it to the runs launched from one project, `None` is every project on this machine;
/// `only` narrows it to one ending. `total` counts every run the narrowing matches, not the page.
pub fn automation_runs_history(
    conn: &Connection,
    project: Option<i64>,
    only: Option<RunOutcome>,
    offset: usize,
    limit: usize,
) -> Result<RunHistoryPage> {
    use crate::model::AutomationRunStatus as S;
    const R: col::automation_run::Cols = col::automation_run::ALL;
    let completed = || Pred::eq(R.status, S::Completed.as_str());
    let canceled = || Pred::eq(R.status, S::Canceled.as_str());
    let seen_failure =
        || Pred::eq(R.status, S::Failed.as_str()).and(Pred::is_not_null(R.acknowledged_at));
    let within = |pred: Pred| match project {
        Some(project) => pred.and(Pred::eq(R.project_id, project)),
        None => pred,
    };
    let count = |pred: &Pred| -> Result<usize> {
        let mut counted = Select::new();
        let matched = counted.count_all();
        let mut count = Sql::from(&counted, R.table);
        count.push_where(Some(pred));
        Ok(conn
            .query_row(count.text(), rusqlite::params_from_iter(count.params()), |r| matched.get(r))
            .map_err(StoreEngineError::from)? as usize)
    };

    let by_ending = RunEndings {
        completed: count(&within(completed()))?,
        failed: count(&within(seen_failure()))?,
        canceled: count(&within(canceled()))?,
    };
    let (pred, total) = match only {
        None => (
            within(completed().or(canceled()).or(seen_failure())),
            by_ending.completed + by_ending.failed + by_ending.canceled,
        ),
        Some(RunOutcome::Completed) => (within(completed()), by_ending.completed),
        Some(RunOutcome::Failed) => (within(seen_failure()), by_ending.failed),
        Some(RunOutcome::Canceled) => (within(canceled()), by_ending.canceled),
    };

    let runs = automation_run_rows(conn, &pred, Some(limit as i64), offset as i64)?;
    Ok(RunHistoryPage { runs, total, by_ending })
}

/// The `automation_run` rows matching `pred`, newest first, skipping `offset` and at most `limit` of
/// them.
fn automation_run_rows(
    conn: &Connection,
    pred: &Pred,
    limit: Option<i64>,
    offset: i64,
) -> Result<Vec<crate::model::AutomationRun>> {
    let sql = automation_run_rows_sql(pred, limit, offset);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), super::hydrate::automation_run_row)
        .map_err(StoreEngineError::from)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreEngineError::from)?;
    Ok(rows)
}

/// The SQL [`automation_run_rows`] runs.
fn automation_run_rows_sql(pred: &Pred, limit: Option<i64>, offset: i64) -> Sql {
    const R: col::automation_run::Cols = col::automation_run::ALL;
    let mut sql = Sql::new(format!("SELECT * FROM {}", R.table.name()));
    sql.push_where(Some(pred)).order_by([Sort::by(R.id).desc()]);
    // `LIMIT -1` = no limit, which is what an `OFFSET` needs in front of it.
    sql.limit(limit.unwrap_or(-1));
    if offset > 0 {
        sql.offset(offset);
    }
    sql
}

/// The runs filed under one project, for the project delete's walk.
pub fn automation_run_ids_in_project(conn: &Connection, project_id: i64) -> Result<Vec<i64>> {
    const R: col::automation_run::Cols = col::automation_run::ALL;
    select_ids(conn, R.id, Some(&Pred::eq(R.project_id, project_id)))
}

/// The tasks one run worked on, as rows of the run.
pub fn automation_run_task_ids(conn: &Connection, run_id: i64) -> Result<Vec<i64>> {
    const T: col::automation_run_task::Cols = col::automation_run_task::ALL;
    select_ids(conn, T.id, Some(&Pred::eq(T.run_id, run_id)))
}

/// The tasks one run's rounds passed to another role, as rows of the run.
pub fn automation_run_pass_ids(conn: &Connection, run_id: i64) -> Result<Vec<i64>> {
    const P: col::automation_run_pass::Cols = col::automation_run_pass::ALL;
    select_ids(conn, P.id, Some(&Pred::eq(P.run_id, run_id)))
}

/// **The tasks one run's rounds passed to another role**, in the order they were filed.
pub fn automation_run_passes_of(
    conn: &Connection,
    run_id: i64,
) -> Result<Vec<crate::model::AutomationRunPass>> {
    const P: col::automation_run_pass::Cols = col::automation_run_pass::ALL;
    automation_rows(
        conn,
        P.table,
        &Pred::eq(P.run_id, run_id),
        &[Sort::by(P.id)],
        super::hydrate::automation_run_pass_row,
    )
}

/// **The role each of these tasks was last passed on from**, by the task and the role it was passed to —
/// the role of the round behind the newest pass between the two, `None` where that round had no role or
/// the role has since been taken out. A task never passed to a role is not among them under it. What says
/// which role a task waiting to be taken came from.
pub fn automation_run_passed_from(conn: &Connection, task_ids: &[i64]) -> Result<HashMap<(i64, i64), Option<i64>>> {
    const P: col::automation_run_pass::Cols = col::automation_run_pass::of("p");
    const R: col::automation_run_task::Cols = col::automation_run_task::of("r");
    let mut found = HashMap::new();
    if task_ids.is_empty() {
        return Ok(found);
    }
    let mut sel = Select::new();
    // Present by the WHERE.
    let (task, to, from) = (sel.col(P.task_id.required()), sel.col(P.to_role_id), sel.col(R.role_id));
    let mut sql = Sql::from(&sel, P.table);
    sql.left_join(R.table, same(R.id, P.run_task_id))
        .push_where(Some(&Pred::is_in(P.task_id, task_ids.iter().copied())))
        .order_by([Sort::by(P.id).desc()]);
    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let mut rows = stmt.query(rusqlite::params_from_iter(sql.params())).map_err(StoreEngineError::from)?;
    while let Some(r) = rows.next().map_err(StoreEngineError::from)? {
        // Newest first, so the first one met for the two is the one that stands.
        if let Some(to) = to.get(r)? {
            found.entry((task.get(r)?, to)).or_insert(from.get(r)?);
        }
    }
    Ok(found)
}

/// **The tasks passed to another role from these spots of a picture**, by the runs of every version of
/// it, newest first — what the build screen reads the title a spot last passed on by.
pub fn automation_run_passes_at(
    conn: &Connection,
    placement_ids: &[i64],
) -> Result<Vec<crate::model::AutomationRunPass>> {
    const P: col::automation_run_pass::Cols = col::automation_run_pass::ALL;
    if placement_ids.is_empty() {
        return Ok(Vec::new());
    }
    automation_rows(
        conn,
        P.table,
        &Pred::is_in(P.placement_id, placement_ids.iter().copied()),
        &[Sort::by(P.id).desc()],
        super::hydrate::automation_run_pass_row,
    )
}

/// The step executions of one run.
pub fn automation_run_step_ids(conn: &Connection, run_id: i64) -> Result<Vec<i64>> {
    const S: col::automation_run_step::Cols = col::automation_run_step::ALL;
    select_ids(conn, S.id, Some(&Pred::eq(S.run_id, run_id)))
}

/// The values that went in or out of one step execution. `from_run_step_id` names another execution of
/// the same run, so a value is read by the step that received it and the whole set goes before any
/// execution row does.
pub fn automation_run_value_ids(conn: &Connection, run_step_id: i64) -> Result<Vec<i64>> {
    const V: col::automation_run_value::Cols = col::automation_run_value::ALL;
    select_ids(conn, V.id, Some(&Pred::eq(V.run_step_id, run_step_id)))
}

/// The `automation_run_task` record with this id.
pub fn automation_run_task(conn: &Connection, id: i64) -> Result<Option<crate::model::AutomationRunTask>> {
    super::hydrate::row_by_id(conn, "automation_run_task", id, super::hydrate::automation_run_task_row)
}

/// The `automation_run_step` record with this id.
pub fn automation_run_step(conn: &Connection, id: i64) -> Result<Option<crate::model::AutomationRunStep>> {
    super::hydrate::row_by_id(conn, "automation_run_step", id, super::hydrate::automation_run_step_row)
}

/// **The stretch a run is in right now** — the task row with the highest `seq`, or `None` before the
/// first step has opened one. A run moves forward through these, so the last one raised is the current
/// one; there is no column saying so, because a second answer to "which one is current" is a second
/// place for it to be wrong.
pub fn automation_run_task_last(
    conn: &Connection,
    run_id: i64,
) -> Result<Option<crate::model::AutomationRunTask>> {
    const T: col::automation_run_task::Cols = col::automation_run_task::ALL;
    Ok(automation_rows(
        conn,
        T.table,
        &Pred::eq(T.run_id, run_id),
        &[Sort::by(T.seq).desc(), Sort::by(T.id).desc()],
        super::hydrate::automation_run_task_row,
    )?
    .into_iter()
    .next())
}

/// The stretches of one run, in the order it walked them.
pub fn automation_run_tasks_of(
    conn: &Connection,
    run_id: i64,
) -> Result<Vec<crate::model::AutomationRunTask>> {
    const T: col::automation_run_task::Cols = col::automation_run_task::ALL;
    automation_rows(
        conn,
        T.table,
        &Pred::eq(T.run_id, run_id),
        &[Sort::by(T.seq), Sort::by(T.id)],
        super::hydrate::automation_run_task_row,
    )
}

/// **Every stretch of every run that worked one task** — the chain from a task back to what handled it.
///
/// A task is reached from a run rather than the other way round everywhere else, and this is the one
/// read that goes the other way: what a later session asks of a task is how it was worked, and nothing
/// on the task itself says so.
pub fn automation_run_tasks_for_task(
    conn: &Connection,
    task_id: i64,
) -> Result<Vec<crate::model::AutomationRunTask>> {
    const T: col::automation_run_task::Cols = col::automation_run_task::ALL;
    automation_rows(
        conn,
        T.table,
        &Pred::eq(T.task_id, task_id),
        &[Sort::by(T.id)],
        super::hydrate::automation_run_task_row,
    )
}

/// **The round a task was filed as the failure of** — the stretch whose `incident_task_id` names it,
/// the newest where more than one does. `None` for a task no failed round was filed as.
///
/// Read whatever has become of the run since: a failure that has been acknowledged has left the
/// "running" tab for the history (`AMB-D-955`), and the task filed for it is still the way back to the
/// round that fell.
pub fn automation_run_task_of_incident(
    conn: &Connection,
    task_id: i64,
) -> Result<Option<crate::model::AutomationRunTask>> {
    const T: col::automation_run_task::Cols = col::automation_run_task::ALL;
    Ok(automation_rows(
        conn,
        T.table,
        &Pred::eq(T.incident_task_id, task_id),
        &[Sort::by(T.id).desc()],
        super::hydrate::automation_run_task_row,
    )?
    .into_iter()
    .next())
}

/// The step executions of one run, in the order they happened.
pub fn automation_run_steps_of(
    conn: &Connection,
    run_id: i64,
) -> Result<Vec<crate::model::AutomationRunStep>> {
    const S: col::automation_run_step::Cols = col::automation_run_step::ALL;
    automation_rows(
        conn,
        S.table,
        &Pred::eq(S.run_id, run_id),
        &[Sort::by(S.seq), Sort::by(S.id)],
        super::hydrate::automation_run_step_row,
    )
}

/// The step executions of one stretch of a run, in the order they happened — the story a later step of
/// the same stretch is handed.
pub fn automation_run_steps_of_task(
    conn: &Connection,
    run_task_id: i64,
) -> Result<Vec<crate::model::AutomationRunStep>> {
    const S: col::automation_run_step::Cols = col::automation_run_step::ALL;
    automation_rows(
        conn,
        S.table,
        &Pred::eq(S.run_task_id, run_task_id),
        &[Sort::by(S.seq), Sort::by(S.id)],
        super::hydrate::automation_run_step_row,
    )
}

/// The values one step execution received or produced.
pub fn automation_run_values_of(
    conn: &Connection,
    run_step_id: i64,
) -> Result<Vec<crate::model::AutomationRunValue>> {
    const V: col::automation_run_value::Cols = col::automation_run_value::ALL;
    automation_rows(
        conn,
        V.table,
        &Pred::eq(V.run_step_id, run_step_id),
        &[Sort::by(V.id)],
        super::hydrate::automation_run_value_row,
    )
}

/// **The values handed on from any of these step executions** (`from_run_step_id`), wherever they went
/// in.
pub fn automation_run_values_handed_from(
    conn: &Connection,
    run_step_ids: &[i64],
) -> Result<Vec<crate::model::AutomationRunValue>> {
    const V: col::automation_run_value::Cols = col::automation_run_value::ALL;
    automation_rows(
        conn,
        V.table,
        &Pred::is_in(V.from_run_step_id, run_step_ids.iter().copied()),
        &[Sort::by(V.id)],
        super::hydrate::automation_run_value_row,
    )
}

/// The run a step execution belongs to — the first hop of its reach, since the run knows the project.
pub fn automation_run_step_run(conn: &Connection, id: i64) -> Result<Option<i64>> {
    const S: col::automation_run_step::Cols = col::automation_run_step::ALL;
    scalar_by_id(conn, S.id, S.run_id, id)
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::store_engine::StoreEngine;
    use rusqlite::types::Value;

    /// A field value for a record these tests write.
    fn text(s: &str) -> Value {
        Value::Text(s.to_string())
    }

    /// **Several sort keys, separated by commas, are one sort**: each key is checked as one alone is, and
    /// a key nothing answers to anywhere in the list refuses the whole.
    #[test]
    fn several_sort_keys_are_one_sort() {
        assert!(is_task_sort("priority,created"));
        assert!(is_task_sort("-due,created"));
        assert!(!is_task_sort("priority,nope"));
        assert!(!is_task_sort("priority,"));
        assert_eq!(order_by("priority,created").expect("sort").len(), 3, "both keys, then the id");
    }

    /// What a watcher leans on: `data_version` moves when **another** connection commits — including a
    /// commit that lands only in the WAL, where the main file's mtime never moves — and stays put for
    /// the connection's own writes, which is what lets the GUI tell an external write apart from its own.
    #[test]
    fn data_version_moves_for_another_connections_commit_and_not_for_ones_own() {
        let dir = amenbo_scratch::scratch("dataversion");
        let path = dir.join("store.sqlite");

        let watcher = StoreEngine::open(&path).unwrap();
        let writer = StoreEngine::open(&path).unwrap();
        let seen = data_version(watcher.conn()).unwrap();

        // The watcher's own write is not news to the watcher.
        let tx = watcher.write().unwrap();
        tx.put_record("task", 1, &[("title", text("自分の書き込み"))]).unwrap();
        tx.commit().unwrap();
        assert_eq!(data_version(watcher.conn()).unwrap(), seen, "one's own commit is not a change to detect");

        // Another connection's — the CLI, the AI, another window — is.
        let tx = writer.write().unwrap();
        tx.put_record("task", 2, &[("title", text("外からの書き込み"))]).unwrap();
        tx.commit().unwrap();
        assert_ne!(
            data_version(watcher.conn()).unwrap(),
            seen,
            "an external commit moves it, WAL or not"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// `task_title` resolves a live task's projected title and yields `None` for an unknown id.
    #[test]
    fn task_title_resolves_live_task_and_none_for_unknown() {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        e.put_record("task", 1, &[("title", text("Buy milk"))]).unwrap();
        let conn = e.conn();
        assert_eq!(task_title(conn, 1).unwrap().as_deref(), Some("Buy milk"));
        assert_eq!(task_title(conn, 999).unwrap(), None);
    }

    /// `decision_title` resolves a decision's projected title (None for unknown), and
    /// `decision_comment_list` returns its comments oldest-first, without other decisions' comments.
    #[test]
    fn decision_title_and_comment_list_from_read_model() {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        e.put_record("decision", 1, &[("title", text("RDB を真実源にする"))]).unwrap();
        e.put_record("decision", 2, &[("title", text("別の決定"))]).unwrap();
        let comment = |id: i64, decision_id: &str, body: &str, at: &str| {
            let cols = vec![
                ("decision_id", text(decision_id)),
                ("author_kind", text("ai")),
                ("text", text(body)),
                ("created_at", text(at)),
            ];
            e.put_record("decision_comment", id, &cols).unwrap();
        };
        // d1: two comments, inserted out of order; d2: one comment (must not leak).
        comment(2, "1", "二番目", "2026-07-02T00:00:00Z");
        comment(1, "1", "一番目", "2026-07-01T00:00:00Z");
        comment(4, "2", "別決定のコメント", "2026-07-01T00:00:00Z");

        let conn = e.conn();
        assert_eq!(decision_title(conn, 1).unwrap().as_deref(), Some("RDB を真実源にする"));
        assert_eq!(decision_title(conn, 999).unwrap(), None);

        let rows = decision_comment_list(conn, 1).unwrap();
        let texts: Vec<&str> = rows.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, vec!["一番目", "二番目"], "oldest-first, no d2 leak");
    }

    /// One open task assigned to the human, with `cols` written over that. Naming a column twice keeps the
    /// later value.
    fn inbox_task(e: &StoreEngine, id: i64, cols: &[(&'static str, &str)]) {
        let mut all: Vec<(&'static str, Value)> = vec![
            ("title", text(&format!("task {id}"))),
            ("status", text("todo")),
            ("assignee_kind", text("human")),
            ("created_by_kind", text("human")),
        ];
        for &(name, value) in cols {
            all.retain(|(n, _)| *n != name);
            all.push((name, text(value)));
        }
        e.put_record("task", id, &all).unwrap();
    }

    fn inbox_comment(e: &StoreEngine, id: i64, task: i64, author: &str, at: &str) {
        let cols = [
            ("task_id", Value::Integer(task)),
            ("author_kind", text(author)),
            ("created_at", text(at)),
        ];
        e.put_record("task_comment", id, &cols).unwrap();
    }

    fn inbox_ids(e: &StoreEngine, limit: usize, offset: usize) -> Vec<i64> {
        let page = inbox_page(e.conn(), crate::reach::Reach::All, limit, offset).unwrap();
        page.items.iter().map(|i| i.task_id).collect()
    }

    /// Who is in the inbox: an open task on the human that the AI either created and nobody started, or has
    /// commented on. Archiving takes it out and unarchiving puts it back; having looked at it does neither.
    #[test]
    fn the_inbox_holds_what_the_ai_handed_over_or_commented_on() {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        let day = "2026-06-01T00:00:00Z";
        inbox_task(&e, 1, &[("created_by_kind", "ai")]); // handed over → in
        inbox_task(&e, 2, &[("created_by_kind", "ai"), ("status", "in_progress")]); // started → out
        inbox_task(&e, 3, &[]); // the human's own → out
        inbox_task(&e, 4, &[("status", "blocked")]); // commented on by the AI → in
        inbox_task(&e, 5, &[]); // commented on by the human alone → out
        inbox_task(&e, 6, &[("status", "done")]); // ended → out
        inbox_task(&e, 7, &[("status", "rejected")]); // ended → out
        inbox_task(&e, 8, &[("assignee_kind", "ai"), ("created_by_kind", "ai")]); // the AI's own work → out
        inbox_task(&e, 9, &[("created_by_kind", "ai")]); // archived → out
        for (id, task) in [(1, 4), (2, 6), (3, 7), (4, 8), (5, 9)] {
            inbox_comment(&e, id, task, "ai", day);
        }
        inbox_comment(&e, 6, 5, "human", day);
        crate::overview::inbox_archive_add(&e, 9).unwrap();
        crate::overview::mark_task_seen(&e, 4, "2026-07-01T00:00:00Z").unwrap();

        let page = inbox_page(e.conn(), crate::reach::Reach::All, 50, 0).unwrap();
        assert_eq!(page.total, 2);
        assert_eq!(page.items.iter().map(|i| i.task_id).collect::<Vec<_>>(), vec![4, 1]);
        assert_eq!(inbox_standing(e.conn(), crate::reach::Reach::All).unwrap().total, 2);

        crate::overview::inbox_archive_remove(&e, 9).unwrap();
        assert_eq!(inbox_ids(&e, 50, 0), vec![4, 9, 1], "unarchived, it is back");
    }

    /// The inbox's order: the newer of the assignment and the AI's newest comment, latest first, and the
    /// undated last. Tasks of one instant keep one order, so pages neither repeat a task nor drop one.
    #[test]
    fn the_inbox_is_ordered_by_what_last_brought_each_task() {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        let by_ai = ("created_by_kind", "ai");
        let tie = "2026-06-03T00:00:00Z";
        inbox_task(&e, 1, &[by_ai]); // undated
        inbox_task(&e, 2, &[by_ai, ("assigned_at", tie), ("order_key", "b")]);
        inbox_task(&e, 3, &[by_ai, ("assigned_at", tie), ("order_key", "a")]);
        inbox_task(&e, 4, &[("assigned_at", "2026-06-01T00:00:00Z"), ("order_key", "z")]); // commented at the tie
        inbox_task(&e, 5, &[("assigned_at", "2026-06-05T00:00:00Z")]); // assigned after its comment
        inbox_task(&e, 6, &[]); // commented on, its assignment undated
        inbox_comment(&e, 1, 4, "ai", "2026-06-02T00:00:00Z");
        inbox_comment(&e, 2, 4, "ai", tie);
        inbox_comment(&e, 3, 4, "human", "2026-06-09T00:00:00Z"); // the human's own word moves nothing
        inbox_comment(&e, 4, 5, "ai", "2026-06-02T00:00:00Z");
        inbox_comment(&e, 5, 6, "ai", "2026-06-04T00:00:00Z");

        let page = inbox_page(e.conn(), crate::reach::Reach::All, 50, 0).unwrap();
        let read: Vec<(i64, Option<&str>)> =
            page.items.iter().map(|i| (i.task_id, i.triggered_at.as_deref())).collect();
        assert_eq!(
            read,
            vec![
                (5, Some("2026-06-05T00:00:00Z")),
                (6, Some("2026-06-04T00:00:00Z")),
                (4, Some(tie)),
                (3, Some(tie)),
                (2, Some(tie)),
                (1, None),
            ]
        );
        let paged: Vec<i64> = (0..6).flat_map(|n| inbox_ids(&e, 1, n)).collect();
        assert_eq!(paged, vec![5, 6, 4, 3, 2, 1], "one at a time reads the same order");
        assert!(inbox_ids(&e, 50, 6).is_empty());
    }

    /// The unread mark is the AI's comments' alone, and the announcements go by it on a commented task and
    /// by the assignment on the rest — each once.
    #[test]
    fn the_inbox_marks_what_is_unread_and_names_what_to_announce() {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        let by_ai = ("created_by_kind", "ai");
        let (before, at, after) = ("2026-06-01T00:00:00Z", "2026-06-02T00:00:00Z", "2026-06-03T00:00:00Z");
        inbox_task(&e, 1, &[]); // commented on, never looked at
        inbox_task(&e, 2, &[("assigned_at", after)]); // looked at since the comment, assigned later still
        inbox_task(&e, 3, &[]); // commented on since the last look
        inbox_task(&e, 4, &[by_ai, ("assigned_at", at)]); // handed over, never looked at
        inbox_task(&e, 5, &[by_ai, ("assigned_at", at)]); // looked at since
        inbox_task(&e, 6, &[by_ai, ("assigned_at", at)]); // handed over since the last look
        inbox_task(&e, 7, &[by_ai]); // undated and looked at
        for task in [1, 2, 3] {
            inbox_comment(&e, task, task, "ai", at);
        }
        for (task, seen) in [(2, at), (3, before), (5, at), (6, before), (7, before)] {
            crate::overview::mark_task_seen(&e, task, seen).unwrap();
        }

        let page = inbox_page(e.conn(), crate::reach::Reach::All, 50, 0).unwrap();
        let mut unread: Vec<i64> = page.items.iter().filter(|i| i.unread).map(|i| i.task_id).collect();
        unread.sort_unstable();
        assert_eq!(unread, vec![1, 3]);

        let standing = || inbox_standing(e.conn(), crate::reach::Reach::All).unwrap();
        assert_eq!(standing(), InboxStanding { total: 7, arrivals: vec![1, 3, 4, 6] });
        crate::overview::mailbox_notified_add(&e, &[1, 4]).unwrap();
        assert_eq!(standing(), InboxStanding { total: 7, arrivals: vec![3, 6] }, "announced once");
    }

    /// However many tasks the inbox holds, a page names [`INBOX_PAGE_MAX`] of them at most, and every one
    /// of them is on some page.
    #[test]
    fn an_inbox_of_hundreds_is_read_a_page_at_a_time_with_none_left_out() {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        let all = 620;
        for id in 1..=all {
            inbox_task(&e, id, &[("created_by_kind", "ai"), ("assigned_at", "2026-06-01T00:00:00Z")]);
        }
        let whole = inbox_page(e.conn(), crate::reach::Reach::All, usize::MAX, 0).unwrap();
        assert_eq!((whole.total, whole.items.len()), (620, INBOX_PAGE_MAX), "the cap holds over the limit");

        let mut named: Vec<i64> =
            (0..13).flat_map(|n| inbox_ids(&e, INBOX_PAGE_MAX, n * INBOX_PAGE_MAX)).collect();
        assert_eq!(named.len(), 620);
        named.sort_unstable();
        assert_eq!(named, (1..=all).collect::<Vec<_>>());
    }

    /// The archive names what was archived here, highest number first and a page at a time, whatever has
    /// become of the task since. A row whose task is gone is not counted.
    #[test]
    fn the_inbox_archive_is_read_a_page_at_a_time() {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        for id in 1..=60 {
            inbox_task(&e, id, &[("status", if id % 2 == 0 { "done" } else { "todo" })]);
            crate::overview::inbox_archive_add(&e, id).unwrap();
        }
        crate::overview::inbox_archive_add(&e, 999).unwrap();
        let page = |limit, offset| {
            inbox_archived_page(e.conn(), crate::reach::Reach::All, limit, offset).unwrap()
        };
        assert_eq!(page(50, 0), InboxArchivedPage { total: 60, ids: (11..=60).rev().collect() });
        assert_eq!(page(50, 50), InboxArchivedPage { total: 60, ids: (1..=10).rev().collect() });
        assert_eq!(page(usize::MAX, 0).ids.len(), INBOX_PAGE_MAX);
    }

    /// `project_overview` carries per-project open-task counts — live tasks that have not ended
    /// (todo/in_progress/blocked count), grouped by the task's own `project_id`. **Both** terminals are
    /// excluded, `rejected` as much as `done` (`AMB-D-397`): a badge counting work decided against would
    /// show a project as busy over tasks nobody is going to do. Deleted tasks and tasks with no project
    /// are excluded too, and a project with no open tasks reports 0.
    #[test]
    fn project_overview_open_counts() {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        e.put_record("project", 1, &[("name", text("Alpha")), ("order_key", text("a"))]).unwrap();
        e.put_record("project", 2, &[("name", text("Beta")), ("order_key", text("b"))]).unwrap();
        e.put_record("project", 3, &[("name", text("Gamma")), ("order_key", text("c"))]).unwrap();
        let task = |id: i64, project_id: Option<&str>, status: &str| {
            let mut cols = vec![("title", text(&id.to_string())), ("status", text(status))];
            if let Some(pid) = project_id {
                cols.push(("project_id", text(pid)));
            }
            e.put_record("task", id, &cols).unwrap();
        };
        // project 1: todo + in_progress open; a done and a rejected one are both excluded => 2.
        task(1, Some("1"), "todo");
        task(2, Some("1"), "in_progress");
        task(3, Some("1"), "done");
        task(4, Some("1"), "rejected");
        // project 2: a single blocked task still counts as open => 1.
        task(5, Some("2"), "blocked");
        // project 3: only a done task => 0 (badge hidden). A project-less task must not leak into any count.
        task(6, Some("3"), "done");
        task(7, None, "todo");

        let conn = e.conn();
        let by: HashMap<i64, usize> =
            project_overview(conn, crate::reach::Reach::All)
                .unwrap()
                .into_iter()
                .map(|r| (r.id, r.open_count))
                .collect();
        assert_eq!(by.get(&1).copied(), Some(2), "todo+in_progress open; done and rejected both excluded");
        assert_eq!(by.get(&2).copied(), Some(1), "blocked counts as open");
        assert_eq!(by.get(&3).copied(), Some(0), "only a done task => 0");
    }

    /// `project_task_counts` keeps the **two readings of an ended task apart** (`AMB-D-397`).
    /// `completed` counts what was carried out — `done` alone — while every bucket built on "still work"
    /// (overdue / due today / no due day) drops both terminals. So a task decided against belongs to
    /// neither: counting it as completed would claim work that never happened, and leaving it in the due
    /// buckets would keep nagging about a day nobody is going to meet.
    #[test]
    fn project_task_counts_keep_carried_out_and_closed_apart() {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        e.put_record("project", 1, &[("name", text("Alpha")), ("order_key", text("a"))]).unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 7, 25).unwrap();
        // The day column admits a day or nothing at all, so "no due day" is the column left unwritten.
        let task = |id: i64, status: &str, due: Option<&str>| {
            let mut cols = vec![
                ("title", text(&id.to_string())),
                ("status", text(status)),
                ("project_id", text("1")),
            ];
            if let Some(day) = due {
                cols.push(("due_on", text(day)));
            }
            e.put_record("task", id, &cols).unwrap();
        };
        task(1, "todo", Some("2026-07-01")); // overdue, and still work
        task(2, "done", Some("2026-07-01")); // carried out
        task(3, "rejected", Some("2026-07-01")); // over, and never carried out
        task(4, "rejected", None); // …with no day on it either
        task(5, "todo", None);

        let c = project_task_counts(e.conn(), 1, today).unwrap();

        assert_eq!(c.total, 5, "every live task of the project is in the total, however it ended");
        assert_eq!(c.completed, 1, "only the one that was carried out");
        assert_eq!(c.overdue, 1, "the rejected task stops being late the moment it is over");
        assert_eq!(c.no_due, 1, "…and stops being an undated piece of work too");
    }

    /// `placement_siblings` reads a project's placed tasks by `order_key`, then by `id` where two keys
    /// collide — the order the list shows them in — and leaves out the task being moved.
    #[test]
    fn placement_siblings_break_a_key_collision_by_id() {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        e.put_record("project", 1, &[("name", text("Alpha")), ("order_key", text("a"))]).unwrap();
        let task = |id: i64, key: &str| {
            let cols = vec![
                ("title", text(&id.to_string())),
                ("status", text("todo")),
                ("project_id", text("1")),
                ("order_key", text(key)),
            ];
            e.put_record("task", id, &cols).unwrap();
        };
        task(4, "b");
        task(3, "a");
        task(2, "a");
        task(1, "c");

        let ids = |exclude: Option<i64>| -> Vec<i64> {
            placement_siblings(e.conn(), 1, exclude).unwrap().into_iter().map(|(id, _)| id).collect()
        };
        assert_eq!(ids(None), vec![2, 3, 4, 1], "order_key first, then id for the colliding pair");
        assert_eq!(ids(Some(2)), vec![3, 4, 1], "the moved task is left out");
    }

    /// What the tick's banner asks the store: is there open work with a day on it? Both terminals drop out
    /// (`AMB-D-397`), a task with no day is not dated work, and the answer is about the device rather than
    /// any one project — a dated task nobody has placed still counts.
    #[test]
    fn dated_open_work_is_found_wherever_it_sits() {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        e.put_record("project", 1, &[("name", text("Alpha")), ("order_key", text("a"))]).unwrap();
        let task = |id: i64, status: &str, project: Option<&str>, due: Option<&str>| {
            let mut cols = vec![("title", text(&id.to_string())), ("status", text(status))];
            if let Some(p) = project {
                cols.push(("project_id", text(p)));
            }
            if let Some(day) = due {
                cols.push(("due_on", text(day)));
            }
            e.put_record("task", id, &cols).unwrap();
        };

        assert!(!any_open_task_is_dated(e.conn()).unwrap(), "an empty store has nothing owed a warning");

        task(1, "todo", Some("1"), None);
        assert!(!any_open_task_is_dated(e.conn()).unwrap(), "a task with no day is not dated work");

        task(2, "done", Some("1"), Some("2026-07-01"));
        task(3, "rejected", Some("1"), Some("2026-07-01"));
        assert!(!any_open_task_is_dated(e.conn()).unwrap(), "both terminals are over, day or no day");

        // Unplaced, and still the device's answer: the timer is one per machine, not one per board.
        task(4, "blocked", None, Some("2026-07-01"));
        assert!(any_open_task_is_dated(e.conn()).unwrap());
    }

    /// And it is answered off the partial index rather than by reading every task — the point of
    /// `task_by_due`, on the store where the answer is no and every row would otherwise be read to say so.
    #[test]
    fn the_dated_work_question_is_answered_off_the_index() {
        let e = StoreEngine::open_in_memory().unwrap();
        const TA: col::task::Cols = col::task::ALL;
        let mut sel = Select::new();
        let _ = sel.pred(
            Exists::over(TA.id.table())
                .filter(Pred::is_not_null(TA.due_on).and(still_open(TA.status)))
                .pred(),
        );
        let sql = Sql::select(&sel);
        let plan: String = e
            .conn()
            .prepare(&format!("EXPLAIN QUERY PLAN {}", sql.text()))
            .unwrap()
            .query_map(rusqlite::params_from_iter(sql.params()), |r| r.get::<_, String>(3))
            .unwrap()
            .map(|r| r.unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(plan.contains("task_by_due"), "the plan does not seek the index:\n{plan}");
    }

    /// The reads an automation's definition and its runs are made of seek their rows off an index rather
    /// than scanning the table (`AMB-D-1282`): the watch reads them again every second and every run's
    /// start reads them, so a scan would cost a pass over every row ever written, per read. Each plan is
    /// taken over the SQL the read itself runs, built by the same function.
    #[test]
    fn the_automation_reads_seek_an_index() {
        use crate::model::{AutomationLaunchStatus as L, AutomationRunStatus as S};
        const PORT: col::automation_port::Cols = col::automation_port::ALL;
        const EXIT: col::automation_exit::Cols = col::automation_exit::ALL;
        const CFG: col::automation_cfg::Cols = col::automation_cfg::ALL;
        const STEP: col::automation_action_step::Cols = col::automation_action_step::ALL;
        const EDGE: col::automation_edge::Cols = col::automation_edge::ALL;
        const WIRE: col::automation_wire::Cols = col::automation_wire::ALL;
        const PLACEMENT: col::automation_placement::Cols = col::automation_placement::ALL;
        const ROLE: col::automation_role::Cols = col::automation_role::ALL;
        const TRIGGER: col::automation_trigger::Cols = col::automation_trigger::ALL;
        const FILE: col::automation_step_file::Cols = col::automation_step_file::ALL;
        const MCP: col::automation_step_mcp::Cols = col::automation_step_mcp::ALL;
        const LAUNCH: col::automation_launch::Cols = col::automation_launch::ALL;
        const PENDING: col::automation_pending_start::Cols = col::automation_pending_start::ALL;
        const RUN: col::automation_run::Cols = col::automation_run::ALL;
        const PASS: col::automation_run_pass::Cols = col::automation_run_pass::ALL;
        const TASK: col::automation_run_task::Cols = col::automation_run_task::ALL;
        const VALUE: col::automation_run_value::Cols = col::automation_run_value::ALL;
        const ACTION: col::automation_action::Cols = col::automation_action::ALL;
        let rows = |table: Table, pred: Pred, order: &[Sort]| automation_rows_sql(table, &pred, order);
        let ids = |id: Col<Int, NotNull>, pred: Pred| select_ids_sql(id, Some(&pred)).0;
        let under_way = || Pred::is_in(RUN.status, [S::Running.as_str(), S::Paused.as_str()]);
        let reads: Vec<(&str, Sql)> = vec![
            (
                "automation_ports_of",
                rows(
                    PORT.table,
                    Pred::eq(PORT.owner_kind, "action")
                        .and(Pred::eq(PORT.owner_id, 1_i64))
                        .and(Pred::eq(PORT.direction, "in")),
                    &[Sort::by(PORT.order_key), Sort::by(PORT.id)],
                ),
            ),
            (
                "automation_exits_of",
                rows(
                    EXIT.table,
                    Pred::eq(EXIT.owner_kind, "action").and(Pred::eq(EXIT.owner_id, 1_i64)),
                    &[Sort::by(EXIT.order_key), Sort::by(EXIT.id)],
                ),
            ),
            (
                "automation_cfgs_of",
                rows(
                    CFG.table,
                    Pred::eq(CFG.owner_kind, "action").and(Pred::eq(CFG.owner_id, 1_i64)),
                    &[Sort::by(CFG.order_key), Sort::by(CFG.id)],
                ),
            ),
            (
                "automation_action_steps_of",
                rows(STEP.table, Pred::eq(STEP.action_id, 1_i64), &[Sort::by(STEP.order_key), Sort::by(STEP.id)]),
            ),
            (
                "automation_edges_of",
                rows(
                    EDGE.table,
                    Pred::eq(EDGE.owner_kind, "automation").and(Pred::eq(EDGE.owner_id, 1_i64)),
                    &[Sort::by(EDGE.order_key), Sort::by(EDGE.id)],
                ),
            ),
            (
                "automation_wires_of",
                rows(
                    WIRE.table,
                    Pred::eq(WIRE.owner_kind, "automation").and(Pred::eq(WIRE.owner_id, 1_i64)),
                    &[Sort::by(WIRE.id)],
                ),
            ),
            (
                "automation_placements_of",
                rows(
                    PLACEMENT.table,
                    Pred::eq(PLACEMENT.automation_id, 1_i64),
                    &[Sort::by(PLACEMENT.order_key), Sort::by(PLACEMENT.id)],
                ),
            ),
            (
                "automation_roles_of",
                rows(ROLE.table, Pred::eq(ROLE.automation_id, 1_i64), &[Sort::by(ROLE.order_key), Sort::by(ROLE.id)]),
            ),
            (
                "automation_triggers_of",
                rows(
                    TRIGGER.table,
                    Pred::eq(TRIGGER.automation_id, 1_i64),
                    &[Sort::by(TRIGGER.order_key), Sort::by(TRIGGER.id)],
                ),
            ),
            (
                "automation_step_files_of",
                rows(FILE.table, Pred::eq(FILE.step_id, 1_i64), &[Sort::by(FILE.order_key), Sort::by(FILE.id)]),
            ),
            (
                "automation_step_mcps_of",
                rows(MCP.table, Pred::eq(MCP.step_id, 1_i64), &[Sort::by(MCP.order_key), Sort::by(MCP.id)]),
            ),
            (
                "automation_launches_running",
                rows(LAUNCH.table, Pred::eq(LAUNCH.status, L::Running.as_str()), &[Sort::by(LAUNCH.id)]),
            ),
            (
                "automation_pending_starts_of_roles",
                rows(
                    PENDING.table,
                    Pred::is_in(PENDING.role_id, [1_i64, 2]),
                    &[Sort::by(PENDING.created_at), Sort::by(PENDING.id)],
                ),
            ),
            ("automation_run_passes_of", rows(PASS.table, Pred::eq(PASS.run_id, 1_i64), &[Sort::by(PASS.id)])),
            (
                "automation_run_tasks_of",
                rows(TASK.table, Pred::eq(TASK.run_id, 1_i64), &[Sort::by(TASK.seq), Sort::by(TASK.id)]),
            ),
            (
                "automation_run_values_of",
                rows(VALUE.table, Pred::eq(VALUE.run_step_id, 1_i64), &[Sort::by(VALUE.id)]),
            ),
            (
                "automation_action_builtin",
                rows(
                    ACTION.table,
                    Pred::eq(ACTION.builtin, "take-task").and(Pred::eq(ACTION.builtin_version, 1_i64)),
                    &[Sort::by(ACTION.id)],
                ),
            ),
            ("automation_run_ids_running", ids(RUN.id, Pred::eq(RUN.status, S::Running.as_str()))),
            ("automation_run_ids", ids(RUN.id, Pred::eq(RUN.automation_id, 1_i64))),
            (
                "automation_launch_run_ids_under_way",
                ids(RUN.id, Pred::eq(RUN.launch_id, 1_i64).and(under_way())),
            ),
            ("automation_runs_live (under way)", automation_run_rows_sql(&under_way(), None, 0)),
            (
                "automation_runs_live (failed, unseen)",
                automation_run_rows_sql(
                    &Pred::eq(RUN.status, S::Failed.as_str()).and(Pred::is_null(RUN.acknowledged_at)),
                    None,
                    0,
                ),
            ),
        ];

        let e = StoreEngine::open_in_memory().unwrap();
        for (read, sql) in reads {
            let plan: String = e
                .conn()
                .prepare(&format!("EXPLAIN QUERY PLAN {}", sql.text()))
                .unwrap()
                .query_map(rusqlite::params_from_iter(sql.params()), |r| r.get::<_, String>(3))
                .unwrap()
                .map(|r| r.unwrap())
                .collect::<Vec<_>>()
                .join("\n");
            assert!(plan.contains("SEARCH"), "{read} does not seek an index:\n{plan}");
            assert!(!plan.contains("SCAN"), "{read} scans a table:\n{plan}");
        }
    }

    /// `project_overview` carries the display version of the image a project shows for itself, so the
    /// tabs down the edge of the face can draw every project's without asking for one at a time
    /// (`AMB-D-838`). A project nobody registered one for reports `None`, which is what the tabs fall
    /// back to the colour and the first character on.
    #[test]
    fn project_overview_carries_the_registered_icon() {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        e.put_record(
            "project",
            1,
            &[
                ("name", text("Alpha")),
                ("order_key", text("a")),
                ("icon", text("data:image/png;base64,AAAA")),
            ],
        )
        .unwrap();
        e.put_record("project", 2, &[("name", text("Beta")), ("order_key", text("b"))]).unwrap();

        let by: HashMap<i64, Option<String>> = project_overview(e.conn(), crate::reach::Reach::All)
            .unwrap()
            .into_iter()
            .map(|r| (r.id, r.icon))
            .collect();
        assert_eq!(by.get(&1).cloned().flatten().as_deref(), Some("data:image/png;base64,AAAA"));
        assert_eq!(by.get(&2).cloned().flatten(), None, "a project with no icon registered has none");
    }

    /// The dimension ref resolvers answer from the truth source — key or exact name, optionally scoped
    /// to one project. Ambiguity (a name two projects share) comes back as the whole hit set (ascending)
    /// for the caller's `pick_id` to reject.
    #[test]
    fn resolve_dimension_matches_key_or_name_within_a_project() {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        let dim = |id: i64, project_id: &str, name: &str| {
            let cols = vec![("project_id", text(project_id)), ("name", text(name))];
            e.put_record("dimension", id, &cols).unwrap();
        };
        dim(11, "1", "カテゴリー");
        dim(12, "1", "領域");
        dim(21, "2", "カテゴリー"); // same name, other project

        let conn = e.conn();
        // The key resolves exactly — a leading digit of it names nothing (no prefix matching).
        assert_eq!(resolve_dimension_in(conn, None, "11").unwrap(), vec![11]);
        assert!(resolve_dimension_in(conn, None, "1").unwrap().is_empty());
        // Exact name, unscoped → both projects' axes; scoped → one.
        assert_eq!(resolve_dimension_in(conn, None, "カテゴリー").unwrap(), vec![11, 21]);
        assert_eq!(resolve_dimension_in(conn, Some(1), "カテゴリー").unwrap(), vec![11]);
        // A partial name is not a name match either — both arms are exact.
        assert!(resolve_dimension_in(conn, None, "カテゴ").unwrap().is_empty());
        // A deleted axis has no row, so nothing resolves to it.
        assert!(resolve_dimension_in(conn, None, "13").unwrap().is_empty());
    }

    /// A reference that is not a key resolves to nothing — never to the whole table, and never to a row
    /// whose key merely *starts* with it. Both halves matter: `""` must not hand `pick_id` the only row
    /// of a one-row store (which reads as "resolved" and lets `amenbo task done ""` write it), and `7`
    /// must not reach `77`, keys being decimal — a leading digit is a different number, not an
    /// abbreviation of one.
    #[test]
    fn a_non_key_reference_matches_nothing_not_everything() {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        e.put_record("project", 77, &[("name", text("唯一のPJ"))]).unwrap();
        e.put_record("dimension", 77, &[("project_id", text("77")), ("name", text("唯一の軸"))]).unwrap();
        e.put_record("task_comment", 77, &[("text", text("唯一のコメント"))]).unwrap();

        let conn = e.conn();
        for r in ["", " ", "\t", "7"] {
            assert!(resolve_project(conn, r).unwrap().is_empty(), "project: {r:?}");
            assert!(resolve_dimension_in(conn, None, r).unwrap().is_empty(), "dimension: {r:?}");
            assert!(resolve_task_comment(conn, r).unwrap().is_empty(), "comment: {r:?}");
        }
        // The key itself does hit — which is the proof that the misses above are not just an empty table.
        assert_eq!(resolve_project(conn, "77").unwrap(), vec![77]);
        assert_eq!(resolve_dimension_in(conn, None, "77").unwrap(), vec![77]);
        assert_eq!(resolve_task_comment(conn, "77").unwrap(), vec![77]);
    }

    /// The value resolver is scoped to its axis, and `dimension_id_of_value` names that axis (a value
    /// that is not there has no axis to operate on).
    #[test]
    fn resolve_dimension_value_is_scoped_to_its_axis() {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        let value = |id: i64, dimension_id: &str, name: &str| {
            let cols = vec![("dimension_id", text(dimension_id)), ("name", text(name))];
            e.put_record("dimension_value", id, &cols).unwrap();
        };
        value(1, "1", "バグ");
        value(2, "2", "バグ"); // same name on another axis

        let conn = e.conn();
        assert_eq!(resolve_dimension_value_in(conn, 1, "バグ").unwrap(), vec![1]);
        assert_eq!(resolve_dimension_value_in(conn, 1, "1").unwrap(), vec![1]);
        assert!(resolve_dimension_value_in(conn, 9, "バグ").unwrap().is_empty(), "no axis, no hit");

        assert_eq!(dimension_id_of_value(conn, 2).unwrap(), Some(2));
        assert_eq!(dimension_id_of_value(conn, 999).unwrap(), None, "a value that is not there has no axis");
    }

    /// The cascade sets a dimension delete fans out to (its values, its assignments), the single-select
    /// `(task, dimension)` scan `set` replaces, and the `(task, value)` lookup that makes `set` idempotent.
    #[test]
    fn dimension_cascade_and_assignment_scans() {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        e.put_record("dimension_value", 1, &[("dimension_id", text("1")), ("name", text("A"))])
            .unwrap();
        let assign = |id: i64, task: &str, dim: &str, value: &str| {
            let cols =
                vec![("task_id", text(task)), ("dimension_id", text(dim)), ("value_id", text(value))];
            e.put_record("task_dimension_value", id, &cols).unwrap();
        };
        assign(1, "1", "1", "1");
        assign(2, "2", "1", "1");
        assign(3, "1", "2", "8"); // another axis on the same task

        let conn = e.conn();
        assert_eq!(dimension_value_ids(conn, 1).unwrap(), vec![1]);
        // The one-row invariant per (task, dimension).
        assert_eq!(assignment_ids_on_axis(conn, 1, 1).unwrap(), vec![1]);
        assert_eq!(assignment_ids_on_axis(conn, 1, 2).unwrap(), vec![3], "axes independent");
        assert_eq!(assignment_id(conn, 1, 1).unwrap(), Some(1));
        assert_eq!(assignment_id(conn, 1, 9).unwrap(), None, "an assignment that is not there");
    }

    /// The cycle guard: `dependency_reaches` walks the edges from a seed that is itself in the set and
    /// terminates on an already-cyclic graph. Plus the natural-key edge lookup. (The id set a task delete
    /// reads is [`task_dependency_ids`], covered with the rest of the delete's children in `ops`.)
    #[test]
    fn dependency_reachability_and_edge_sets() {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        let edge = |id: i64, task: &str, blocker: &str| {
            let cols = vec![("task_id", text(task)), ("blocked_by_id", text(blocker))];
            e.put_record("task_dependency", id, &cols).unwrap();
        };
        // Tasks a..f are 1..6: 1 → 2 → 3, and an unrelated 5 → 6.
        edge(1, "1", "2");
        edge(2, "2", "3");
        edge(4, "5", "6");

        let conn = e.conn();
        assert!(dependency_reaches(conn, 1, 2).unwrap(), "direct");
        assert!(dependency_reaches(conn, 1, 3).unwrap(), "transitive");
        assert!(dependency_reaches(conn, 1, 1).unwrap(), "the seed reaches itself");
        assert!(!dependency_reaches(conn, 3, 1).unwrap(), "edges are directed");
        assert!(!dependency_reaches(conn, 1, 6).unwrap(), "disjoint component");

        // A cycle in the store must terminate, not loop.
        edge(5, "3", "1");
        assert!(dependency_reaches(conn, 1, 1).unwrap());
        assert!(dependency_reaches(conn, 2, 1).unwrap(), "2 → 3 → 1");

        assert_eq!(dependency_id(conn, 1, 2).unwrap(), Some(1));
        assert_eq!(dependency_id(conn, 2, 1).unwrap(), None, "direction matters");
        assert_eq!(dependency_id(conn, 3, 4).unwrap(), None, "an edge that is not there");
    }

    /// The top of the subtree `ops::project::delete` deletes child-first: a project's tasks, decisions
    /// and dimensions. Each of those then reads its own children (links, comments, values, assignments)
    /// through the id sets beside these, and deletes them in turn.
    #[test]
    fn project_subtree_sets() {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        let task = |id: i64, project_id: Option<&str>| {
            let mut cols = vec![("title", text(&id.to_string()))];
            if let Some(pid) = project_id {
                cols.push(("project_id", text(pid)));
            }
            e.put_record("task", id, &cols).unwrap();
        };
        task(1, Some("1"));
        task(3, Some("2"));
        task(4, None);

        e.put_record("decision", 1, &[("project_id", text("1")), ("title", text("D1"))]).unwrap();
        e.put_record("decision", 2, &[("project_id", text("2")), ("title", text("D2"))]).unwrap();
        e.put_record("dimension", 1, &[("project_id", text("1")), ("name", text("軸"))]).unwrap();
        e.put_record("dimension", 2, &[("project_id", text("2")), ("name", text("別軸"))]).unwrap();
        // The comment ids a delete op needs, to sweep the attachments hanging off each comment.
        e.put_record("task_comment", 1, &[("task_id", text("1")), ("text", text("x"))]).unwrap();
        e.put_record("decision_comment", 1, &[("decision_id", text("1")), ("text", text("y"))])
            .unwrap();

        let conn = e.conn();
        assert_eq!(task_ids_in_project(conn, 1).unwrap(), vec![1], "no cross-project leak");
        assert!(task_ids_in_project(conn, 9).unwrap().is_empty(), "no project, no tasks");
        assert_eq!(decision_ids_in_project(conn, 1).unwrap(), vec![1_i64], "no cross-project leak");
        assert_eq!(dimension_ids_in_project(conn, 1).unwrap(), vec![1], "no cross-project leak");
        assert_eq!(task_comment_ids(conn, 1).unwrap(), vec![1]);
        assert!(task_comment_ids(conn, 3).unwrap().is_empty());
        assert_eq!(decision_comment_ids(conn, 1).unwrap(), vec![1_i64]);
        assert!(decision_comment_ids(conn, 2).unwrap().is_empty());
    }

    /// The engine reads that carry content are the floor of the containment — a closed reach hands back
    /// its bound project and nothing else, whatever ids or scope the caller asked for. This is the guard
    /// the facade cannot give: a surface that reads the engine straight (the GUI does) declares its reach
    /// in the signature, so a new one cannot forget and be handed every project.
    #[test]
    fn a_closed_reach_holds_every_engine_read_to_its_bound_project() {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        e.put_record("project", 1, &[("name", text("Alpha")), ("order_key", text("a"))]).unwrap();
        e.put_record("project", 2, &[("name", text("Beta")), ("order_key", text("b"))]).unwrap();
        let task = |id: i64, project_id: &str| {
            e.put_record(
                "task",
                id,
                &[
                    ("title", text(&format!("task {id}"))),
                    ("status", text("todo")),
                    ("project_id", text(project_id)),
                    ("assignee_kind", text("human")),
                ],
            )
            .unwrap();
        };
        task(1, "1");
        task(2, "2");
        let ai_comment = |id: i64, task_id: &str| {
            e.put_record(
                "task_comment",
                id,
                &[
                    ("task_id", text(task_id)),
                    ("author_kind", text("ai")),
                    ("text", text("incoming")),
                    ("created_at", text("2026-07-13T00:00:00Z")),
                ],
            )
            .unwrap();
        };
        ai_comment(1, "1");
        ai_comment(2, "2");
        e.put_record("decision", 1, &[("project_id", text("1")), ("title", text("D1"))]).unwrap();
        e.put_record("decision", 2, &[("project_id", text("2")), ("title", text("D2"))]).unwrap();

        let conn = e.conn();
        let bound = crate::reach::Reach::binding(1);

        // Cards: hydration is the last step before content reaches a face, so an out-of-reach id yields
        // no card — it drops out exactly as a non-live id does.
        let (today, now) = (crate::time::today(), crate::time::Timestamp::now());
        let cards = hydrate_task_cards(conn, bound, &[1, 2], today, now).unwrap();
        assert_eq!(cards.iter().map(|c| c.id).collect::<Vec<_>>(), vec![1], "no card from project 2");

        // The overview shows the one project, with its dimensions and counts and no sight of the other.
        let overview = project_overview(conn, bound).unwrap();
        assert_eq!(overview.iter().map(|p| p.id).collect::<Vec<_>>(), vec![1]);

        // The inbox holds only the bound project's tasks, on its page, in its count and among its arrivals…
        let inbox = inbox_page(conn, bound, 50, 0).unwrap();
        assert_eq!((inbox.total, inbox.items.iter().map(|i| i.task_id).collect::<Vec<_>>()), (1, vec![1]));
        assert_eq!(inbox_standing(conn, bound).unwrap(), InboxStanding { total: 1, arrivals: vec![1] });
        // …and so does its archive.
        crate::overview::inbox_archive_add(&e, 1).unwrap();
        crate::overview::inbox_archive_add(&e, 2).unwrap();
        assert_eq!(
            inbox_archived_page(conn, bound, 50, 0).unwrap(),
            InboxArchivedPage { total: 1, ids: vec![1] }
        );

        // Decisions: an unscoped list is filled with the bound project…
        let every = crate::query::DecisionFilter::default();
        let rows = decision_list(conn, bound, None).unwrap();
        assert_eq!(rows.iter().map(|d| d.id).collect::<Vec<_>>(), vec![1]);
        // …and naming another project is refused rather than answered with an empty list (which would be a
        // denial that it exists).
        let refused = |e: StoreEngineError| crate::error::Error::from(e).code().to_string();
        assert_eq!(
            decision_list(conn, bound, Some(2)).err().map(refused).as_deref(),
            Some("out_of_reach")
        );
        assert_eq!(
            decision_page(conn, &DecisionQuery { reach: bound, project_id: 2, ..decisions(&every) })
                .err()
                .map(refused)
                .as_deref(),
            Some("out_of_reach")
        );
        // The bound project's own page still reads.
        assert_eq!(decision_page(conn, &DecisionQuery { reach: bound, ..decisions(&every) }).unwrap().ids, vec![1]);
    }

    /// A page of project 1's decisions, unnarrowed and unpaged, newest first.
    fn decisions(filter: &crate::query::DecisionFilter) -> DecisionQuery<'_> {
        DecisionQuery {
            reach: crate::reach::Reach::All,
            project_id: 1,
            filter,
            states: &[],
            ids: None,
            text: None,
            pin: None,
            order: DecisionOrder::CreatedDesc,
            limit: None,
            offset: 0,
        }
    }

    /// Decisions 1–5 in project 1 and 6 in project 2. 1, 2 and 4 are `decided` and 3 and 5 `rejected`; 4 is
    /// still being written; 5 supersedes 1. 2 and 3 were decided at one moment, and 4 and 5 never were.
    /// The numbers and the moments they were created at do not run together: 1 was created last.
    fn decision_store() -> StoreEngine {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        let day = |d: i64| text(&format!("2026-07-{d:02}T00:00:00Z"));
        for (id, project, status, draft, created, decided) in [
            (1, "1", "decided", 0, 9, Some(10)),
            (2, "1", "decided", 0, 2, Some(5)),
            (3, "1", "rejected", 0, 3, Some(5)),
            (4, "1", "decided", 1, 4, None),
            (5, "1", "rejected", 0, 6, None),
            (6, "2", "decided", 0, 7, Some(7)),
        ] {
            let mut cols = vec![
                ("project_id", text(project)),
                ("title", text(&format!("D{id}"))),
                ("status", text(status)),
                ("draft", Value::Integer(draft)),
                ("created_at", day(created)),
            ];
            cols.extend(decided.map(|d| ("decided_at", day(d))));
            e.put_record("decision", id, &cols).unwrap();
        }
        let edge = [
            ("decision_id", Value::Integer(5)),
            ("target_decision_id", Value::Integer(1)),
            ("kind", text("supersedes")),
        ];
        e.put_record("decision_edge", 1, &edge).unwrap();
        e
    }

    /// The ids of one page, held to a total that counts what the query matches unpaged.
    fn page_of(e: &StoreEngine, q: &DecisionQuery) -> Vec<i64> {
        let page = decision_page(e.conn(), q).unwrap();
        let whole = decision_page(e.conn(), &DecisionQuery { limit: None, offset: 0, ..*q }).unwrap();
        assert_eq!(page.total_matched, whole.ids.len(), "the total counts every match, not the page");
        page.ids
    }

    /// Each order, and what it does with decisions level on the day: they come newest first whichever way
    /// the days run. A decision never decided stands on the day it was created.
    #[test]
    fn a_page_of_decisions_comes_in_the_order_asked_for() {
        let e = decision_store();
        let every = crate::query::DecisionFilter::default();
        let read = |order| page_of(&e, &DecisionQuery { order, ..decisions(&every) });

        assert_eq!(read(DecisionOrder::CreatedDesc), vec![1, 5, 4, 3, 2]);
        assert_eq!(read(DecisionOrder::NumberDesc), vec![5, 4, 3, 2, 1]);
        assert_eq!(read(DecisionOrder::NumberAsc), vec![1, 2, 3, 4, 5]);
        assert_eq!(read(DecisionOrder::DecidedDesc), vec![1, 5, 3, 2, 4]);
        assert_eq!(read(DecisionOrder::DecidedAsc), vec![4, 3, 2, 5, 1]);
    }

    /// The page is cut after the order and the narrowing, and its total is the whole match's on every page,
    /// the count-only one and the one past the end included.
    #[test]
    fn a_page_of_decisions_is_cut_from_the_whole_match() {
        let e = decision_store();
        let every = crate::query::DecisionFilter::default();
        let cut = |limit, offset| {
            let order = DecisionOrder::NumberAsc;
            page_of(&e, &DecisionQuery { order, limit: Some(limit), offset, ..decisions(&every) })
        };

        assert_eq!(cut(2, 0), vec![1, 2]);
        assert_eq!(cut(2, 2), vec![3, 4]);
        assert_eq!(cut(2, 4), vec![5]);
        assert!(cut(2, 6).is_empty());
        assert!(cut(0, 0).is_empty());
    }

    /// The states are ORed with each other and ANDed with the filter, and a decision is in every state that
    /// is true of it: the unfinished 4 is `decided` as well as a draft, the superseded 1 as well.
    #[test]
    fn a_page_of_decisions_is_narrowed_to_any_of_the_states() {
        use DecisionState::{Decided, Draft, Rejected, Superseded};
        let e = decision_store();
        let every = crate::query::DecisionFilter::default();
        let read = |filter, states: &[DecisionState]| {
            page_of(&e, &DecisionQuery { states, order: DecisionOrder::NumberAsc, ..decisions(filter) })
        };

        assert_eq!(read(&every, &[]), vec![1, 2, 3, 4, 5]);
        assert_eq!(read(&every, &[Draft]), vec![4]);
        assert_eq!(read(&every, &[Decided]), vec![1, 2, 4]);
        assert_eq!(read(&every, &[Rejected]), vec![3, 5]);
        assert_eq!(read(&every, &[Superseded]), vec![1]);
        assert_eq!(read(&every, &[Draft, Superseded]), vec![1, 4]);
        assert_eq!(read(&every, &[Rejected, Superseded, Draft]), vec![1, 3, 4, 5]);

        let settled = crate::query::DecisionFilter::parse("draft:no", crate::time::today()).unwrap();
        assert_eq!(read(&settled, &[]), vec![1, 2, 3, 5]);
        assert_eq!(read(&settled, &[Draft, Decided]), vec![1, 2]);
    }

    /// `ids` narrows, `pin` is let in beside it and comes first whatever the order, and the project and the
    /// rest of the narrowing hold them both. No ids found is not the same as no ids given.
    #[test]
    fn a_page_of_decisions_is_narrowed_to_ids_with_the_pinned_one_first() {
        let e = decision_store();
        let every = crate::query::DecisionFilter::default();
        let read = |ids: Option<&[i64]>, pin, order| page_of(&e, &DecisionQuery { ids, pin, order, ..decisions(&every) });
        let (up, down) = (DecisionOrder::NumberAsc, DecisionOrder::NumberDesc);

        assert_eq!(read(None, Some(3), up), vec![3, 1, 2, 4, 5], "a pin alone only reorders");
        assert_eq!(read(Some(&[4, 2]), None, up), vec![2, 4]);
        assert!(read(Some(&[]), None, up).is_empty(), "nothing found is nothing listed");
        assert_eq!(read(Some(&[]), Some(3), up), vec![3]);
        assert_eq!(read(Some(&[1, 5]), Some(3), up), vec![3, 1, 5]);
        assert_eq!(read(Some(&[1, 5]), Some(3), down), vec![3, 5, 1]);
        assert_eq!(read(Some(&[1, 5]), Some(5), up), vec![5, 1], "found and pinned is one decision");
        assert_eq!(read(Some(&[1, 6]), Some(6), up), vec![1], "another project's is neither found nor pinned");

        let states = &[DecisionState::Decided];
        let held = DecisionQuery { ids: Some(&[1, 3]), pin: Some(5), states, ..decisions(&every) };
        assert_eq!(page_of(&e, &held), vec![1]);
        // More ids than SQLite takes as separate variables.
        let many: Vec<i64> = (2..40_000).collect();
        assert_eq!(read(Some(&many), None, up), vec![2, 3, 4, 5]);
        assert_eq!(decision_card_rows(e.conn(), &many).unwrap().len(), 5);
    }

    /// The words narrow a page to the decisions the unpaged listing finds with them, on every face, and the
    /// pinned one is let in beside those. What holds the pin without words holds it with them.
    #[test]
    fn a_page_of_decisions_is_narrowed_to_words_with_the_pinned_one_first() {
        let e = decision_store();
        let put = |dataset: &str, id, cols: &[(&str, Value)]| e.put_record(dataset, id, cols).unwrap();
        put("decision", 1, &[("title", text("索引を持つ"))]);
        put("decision", 2, &[("body", text("索引は使わない"))]);
        put("decision", 6, &[("title", text("索引を別の場所に持つ"))]);
        put("decision_comment", 1, &[("decision_id", Value::Integer(3)), ("text", text("索引の話"))]);
        put("dimension", 1, &[("project_id", Value::Integer(1)), ("name", text("フェーズ"))]);
        put("dimension_value", 1, &[("dimension_id", Value::Integer(1)), ("name", text("索引の期"))]);
        let filed = [("decision_id", 4), ("dimension_id", 1), ("value_id", 1)].map(|(c, v)| (c, Value::Integer(v)));
        put("decision_dimension_value", 1, &filed);
        let attached = [
            ("target_type", text("decision")),
            ("target_id", Value::Integer(5)),
            ("kind", text("blob")),
            ("filename", text("索引ログ.md")),
        ];
        put("attachment", 1, &attached);

        let every = crate::query::DecisionFilter::default();
        let worded = |words, pin| {
            let order = DecisionOrder::NumberAsc;
            DecisionQuery { text: Some(words), pin, order, ..decisions(&every) }
        };
        let read = |words, pin| page_of(&e, &worded(words, pin));
        for (words, found) in [
            ("索引", vec![1, 2, 3, 4, 5]),
            ("索引 持つ", vec![1]),
            ("D2 使わない", vec![2]),
            ("索引の話", vec![3]),
            ("フェーズ 索引の期 d4", vec![4]),
            ("ログ", vec![5]),
            ("索引 どこにもない", vec![]),
            (" \u{3000}", vec![1, 2, 3, 4, 5]),
        ] {
            assert_eq!(read(words, None), found, "{words:?}");
            let params = crate::query::DecisionListParams {
                project_id: Some(1),
                text: Some(words.to_string()),
                sort: "number".to_string(),
                ..Default::default()
            };
            let listed = crate::query::decision_list(e.conn(), crate::reach::Reach::All, params).unwrap();
            assert_eq!(listed.decisions.iter().map(|d| d.id).collect::<Vec<_>>(), found, "{words:?}: the listing");
        }

        assert_eq!(read("持つ", Some(3)), vec![3, 1], "let in though the word is not on it");
        assert_eq!(read("どこにもない", Some(3)), vec![3]);
        assert_eq!(read(" ", Some(3)), vec![3, 1, 2, 4, 5], "blank is no search, and the pin only reorders");
        assert_eq!(read("持つ", Some(6)), vec![1], "another project's is neither found nor pinned");
        let states = &[DecisionState::Decided];
        assert_eq!(page_of(&e, &DecisionQuery { states, ..worded("索引", Some(3)) }), vec![1, 2, 4]);
        assert_eq!(page_of(&e, &DecisionQuery { ids: Some(&[2, 3]), ..worded("使わない", None) }), vec![2]);

        let paged: Vec<i64> = (0..3)
            .flat_map(|n| page_of(&e, &DecisionQuery { limit: Some(2), offset: n * 2, ..worded("索引", Some(4)) }))
            .collect();
        assert_eq!(paged, vec![4, 1, 2, 3, 5], "the pages hold every match once");
    }

    /// The candidates of `decision_id` for `text`, by id.
    fn candidates(e: &StoreEngine, decision_id: i64, text: &str) -> Vec<i64> {
        let found = decision_edge_candidates(e.conn(), crate::reach::Reach::All, decision_id, text).unwrap();
        found.iter().map(|d| d.id).collect()
    }

    /// A decision is offered every other one of its project, whatever state it is in, newest first — but not
    /// the ones it has an edge with, of any kind and drawn from either end.
    #[test]
    fn edge_candidates_leave_out_the_decision_and_the_ones_it_is_tied_to() {
        let e = decision_store();
        assert_eq!(candidates(&e, 3, ""), vec![1, 5, 4, 2]);
        assert_eq!(candidates(&e, 3, "  "), vec![1, 5, 4, 2], "blank is no narrowing");
        assert_eq!(candidates(&e, 1, ""), vec![4, 3, 2], "5 superseded it");
        assert_eq!(candidates(&e, 5, ""), vec![4, 3, 2], "and is not offered it back");
        assert!(candidates(&e, 6, "").is_empty(), "another project's are not offered");
        assert!(candidates(&e, 99, "").is_empty());

        for (id, from, to, kind) in [(2, 3, 2, "amends"), (3, 4, 3, "builds_on")] {
            let edge = [
                ("decision_id", Value::Integer(from)),
                ("target_decision_id", Value::Integer(to)),
                ("kind", text(kind)),
            ];
            e.put_record("decision_edge", id, &edge).unwrap();
        }
        assert_eq!(candidates(&e, 3, ""), vec![1, 5]);

        // What stands on a candidate comes with it, for the warning before a supersede.
        let found = decision_edge_candidates(e.conn(), crate::reach::Reach::All, 3, "").unwrap();
        assert_eq!(found[0].superseded_by.iter().map(|d| d.id).collect::<Vec<_>>(), vec![5]);

        let refused = decision_edge_candidates(e.conn(), crate::reach::Reach::Project { id: 2 }, 3, "");
        let code = refused.err().map(|e| crate::error::Error::from(e).code().to_string());
        assert_eq!(code.as_deref(), Some("out_of_reach"));
    }

    /// The text is found anywhere in the ref or the title, as one string taken literally, and case is folded
    /// past ASCII.
    #[test]
    fn edge_candidates_are_narrowed_by_a_part_of_the_ref_or_the_title() {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        for (id, title) in [
            (1, "起点"),
            (7, "Äpfel ＡＢＣ"),
            (8, "100% of a_b"),
            (70, "Read The Store"),
            (71, "一覧は 7 件ずつ"),
        ] {
            let cols = [
                ("project_id", text("1")),
                ("title", text(title)),
                ("status", text("decided")),
                ("created_at", text("2026-07-01T00:00:00Z")),
            ];
            e.put_record("decision", id, &cols).unwrap();
        }
        let read = |text| candidates(&e, 1, text);

        assert_eq!(read("amb"), vec![71, 70, 8, 7], "the later number first at one moment");
        assert_eq!(read("d-7"), vec![71, 70, 7]);
        assert_eq!(read("AMB-D-70"), vec![70]);
        assert_eq!(read("7"), vec![71, 70, 7]);
        assert_eq!(read(" 7 件 "), vec![71], "trimmed at the ends, and whole in between");
        assert_eq!(read("the store"), vec![70]);
        assert!(read("store read").is_empty(), "not a search by words");
        assert_eq!(read("äPFEL"), vec![7]);
        assert_eq!(read("ａｂｃ"), vec![7]);
        assert!(read("abc").is_empty(), "width is not folded");
        assert_eq!(read("%"), vec![8]);
        assert_eq!(read("_"), vec![8]);
    }

    /// The cut comes after the leaving out: the decisions tied to this one take none of the places.
    #[test]
    fn edge_candidates_are_cut_after_the_tied_ones_are_left_out() {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        let last = 2 * EDGE_CANDIDATES as i64;
        for id in 1..=last {
            let cols = [
                ("project_id", text("1")),
                ("title", text("同じ題")),
                ("status", text("decided")),
                ("created_at", text("2026-07-01T00:00:00Z")),
            ];
            e.put_record("decision", id, &cols).unwrap();
        }
        // The newest ten are tied to 1.
        for id in last - 9..=last {
            let edge = [
                ("decision_id", Value::Integer(id)),
                ("target_decision_id", Value::Integer(1)),
                ("kind", text("builds_on")),
            ];
            e.put_record("decision_edge", id, &edge).unwrap();
        }
        let want: Vec<i64> = (1..=last - 10).rev().take(EDGE_CANDIDATES).collect();
        assert_eq!(candidates(&e, 1, ""), want);
        assert_eq!(candidates(&e, 1, "同じ"), want);
    }

    /// `decision_card_rows` and `dimension_assignments_of_decisions` read a page at once, and what each
    /// decision gets is what reading it alone gives: its linked tasks in link order, its edges both ways in
    /// the order they were drawn, and every value it has on an axis. The page's own narrowing by those values
    /// ORs within an axis and ANDs across them.
    #[test]
    fn a_page_of_decisions_reads_each_one_the_way_a_single_read_does() {
        use crate::model::ActorKind;
        use crate::ops::test_support::{mk_project, mk_task_in};
        use crate::ops::{decision, dimension};

        let engine = StoreEngine::open_in_memory().unwrap();
        let tx = engine.write().unwrap();
        let pid = mk_project(&tx, "amenbo 開発");
        let mk = |title: &str| {
            let new = decision::NewDecision {
                title: title.into(),
                body: format!("{title}の本文"),
                project_id: pid,
                made_in: None,
                proposed_by: None,
            };
            decision::add(&tx, new).unwrap().id
        };
        let (premise, successor, full, plain) = (mk("前提"), mk("後継"), mk("全部ある"), mk("何もない"));
        let follower = mk("後に続く");
        decision::finish_writing(&tx, premise, None, ActorKind::Ai).unwrap();
        decision::supersede(&tx, successor, premise).unwrap();
        decision::builds_on(&tx, full, premise).unwrap();
        decision::amend(&tx, full, successor).unwrap();
        decision::builds_on(&tx, follower, full).unwrap();

        let first = mk_task_in(&tx, "先のタスク", Some(pid));
        let second = mk_task_in(&tx, "後のタスク", Some(pid));
        decision::link(&tx, full, second).unwrap();
        decision::link(&tx, full, first).unwrap();
        decision::link(&tx, premise, first).unwrap();

        // Two axes. `full` carries two values of the first, written as rows: what an axis takes at the door
        // is not what is read here.
        let axis = |name: &str| {
            let new = dimension::NewDimension { name: name.into(), ..dimension::NewDimension::default() };
            dimension::add(&tx, pid, new).unwrap().id
        };
        let (area, kind) = (axis("領域"), axis("種別"));
        let value = |axis: i64, name: &str| dimension::value_add(&tx, axis, name, None).unwrap().id;
        let (core, gui, bug) = (value(area, "core"), value(area, "gui"), value(kind, "bug"));
        for (id, (decision, axis, value)) in
            (1..).zip([(full, area, gui), (premise, area, core), (full, kind, bug), (full, area, core)])
        {
            let cols = [
                ("decision_id", Value::Integer(decision)),
                ("dimension_id", Value::Integer(axis)),
                ("value_id", Value::Integer(value)),
            ];
            tx.put_record("decision_dimension_value", id, &cols).unwrap();
        }

        type Refs = Vec<(i64, Option<String>, Option<String>)>;
        type Face = (String, String, bool, Option<i64>, [Refs; 5], Vec<(i64, Option<String>)>, Vec<(i64, String)>);
        let face = |r: &DecisionCardRow| -> Face {
            let refs = |ds: &[DecisionCardRef]| -> Refs {
                ds.iter().map(|d| (d.id, d.name.clone(), d.display_ref.clone())).collect()
            };
            (
                r.title.clone(),
                r.body.clone(),
                r.draft,
                r.project.as_ref().map(|p| p.id),
                [&r.supersedes, &r.superseded_by, &r.amends, &r.amended_by, &r.built_on_by].map(|ds| refs(ds)),
                r.builds_on.iter().map(|p| (p.decision.id, p.superseded_by.clone())).collect(),
                r.linked_tasks.iter().map(|t| (t.task.id, t.status.clone())).collect(),
            )
        };

        let conn = tx.conn();
        let ids = [plain, full, premise, successor, follower, 9999];
        let cards = decision_card_rows(conn, &ids).unwrap();
        let filed = dimension_assignments_of_decisions(conn, &ids).unwrap();
        assert_eq!(cards.len(), 5, "the missing id has no entry");
        for id in [plain, full, premise, successor, follower] {
            let one = decision_card_row(conn, id).unwrap().unwrap();
            assert_eq!(face(&cards[&id]), face(&one), "card {id} reads the same one at a time");
            let alone = decision_dimension_assignments(conn, id).unwrap();
            assert_eq!(filed.get(&id).cloned().unwrap_or_default(), alone, "decision {id}'s values");
        }
        assert!(decision_card_row(conn, 9999).unwrap().is_none());

        let ids_of = |ds: &[DecisionCardRef]| ds.iter().map(|d| d.id).collect::<Vec<_>>();
        let card = &cards[&full];
        assert_eq!(card.linked_tasks.iter().map(|t| t.task.id).collect::<Vec<_>>(), vec![second, first], "link order");
        assert_eq!(ids_of(&card.amends), vec![successor]);
        assert_eq!(ids_of(&card.built_on_by), vec![follower]);
        assert_eq!(card.builds_on[0].decision.id, premise);
        assert_eq!(card.builds_on[0].superseded_by, Some(crate::idref::decision(successor)));
        assert_eq!(ids_of(&cards[&premise].superseded_by), vec![successor]);
        assert_eq!(ids_of(&cards[&premise].built_on_by), vec![full]);
        assert_eq!(ids_of(&cards[&successor].amended_by), vec![full]);
        assert!(cards[&plain].linked_tasks.is_empty() && cards[&plain].builds_on.is_empty());
        assert_eq!(filed[&full], vec![(area, gui), (kind, bug), (area, core)], "every value, in the order filed");
        assert!(!filed.contains_key(&plain), "a decision filed nowhere has no entry");

        let read = |expr: String| {
            let mut filter = crate::query::DecisionFilter::parse(&expr, crate::time::today()).unwrap();
            filter.resolve(conn).unwrap();
            let q = DecisionQuery { project_id: pid, order: DecisionOrder::NumberAsc, ..decisions(&filter) };
            decision_page(conn, &q).unwrap().ids
        };
        assert_eq!(read(format!("dim:{area}={core}")), vec![premise, full]);
        assert_eq!(read(format!("dim:{area}={gui} dim:{area}={core}")), vec![premise, full], "one axis ORs");
        assert_eq!(read(format!("dim:{area}={core} dim:{kind}={bug}")), vec![full], "two axes AND");

        assert!(decision_card_rows(conn, &[]).unwrap().is_empty());
        assert!(dimension_assignments_of_decisions(conn, &[]).unwrap().is_empty());
    }

    /// A query narrowed to `ids` and `pin`, over every project and unpaged.
    fn narrowed<'a>(filter: &'a Filter, ids: Option<&'a [i64]>, pin: Option<i64>, sort: &'a str) -> TaskQuery<'a> {
        TaskQuery {
            reach: crate::reach::Reach::All,
            project_id: None,
            filter,
            ids,
            text: None,
            pin,
            sort,
            today: crate::time::today(),
            now: crate::time::Timestamp::now(),
            limit: None,
            offset: None,
        }
    }

    /// Tasks 1–4 in project 1 and task 5 in project 2, titled `a` to `e` in id order. Task 4 is done.
    fn narrowing_store() -> StoreEngine {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        for (id, title, status, project) in [
            (1, "a", "todo", "1"),
            (2, "b", "todo", "1"),
            (3, "c", "todo", "1"),
            (4, "d", "done", "1"),
            (5, "e", "todo", "2"),
        ] {
            let cols = [("title", text(title)), ("status", text(status)), ("project_id", text(project))];
            e.put_record("task", id, &cols).unwrap();
        }
        e
    }

    /// `ids` narrows, `pin` is let in beside it and comes first, and the total counts what the page holds.
    /// No ids found is not the same as no ids given.
    #[test]
    fn a_task_list_is_narrowed_to_ids_with_the_pinned_task_first() {
        let e = narrowing_store();
        let every = Filter::default();
        let read = |ids: Option<&[i64]>, pin, sort| {
            let page = list_task_ids(e.conn(), &narrowed(&every, ids, pin, sort)).unwrap();
            assert_eq!(page.total_matched, page.ids.len(), "the total counts the same tasks");
            assert_eq!(task_ids(e.conn(), &narrowed(&every, ids, pin, sort)).unwrap(), page.ids);
            page.ids
        };

        assert_eq!(read(None, None, "title"), vec![1, 2, 3, 4, 5]);
        assert_eq!(read(None, Some(3), "title"), vec![3, 1, 2, 4, 5], "a pin alone only reorders");
        assert_eq!(read(Some(&[4, 2]), None, "title"), vec![2, 4]);
        assert!(read(Some(&[]), None, "title").is_empty(), "nothing found is nothing listed");
        assert_eq!(read(Some(&[1, 2]), Some(3), "title"), vec![3, 1, 2]);
        assert_eq!(read(Some(&[1, 2]), Some(3), "-title"), vec![3, 2, 1], "first in a reversed sort too");
        assert_eq!(read(Some(&[1, 2]), Some(2), "title"), vec![2, 1], "found and pinned is one task");
        assert_eq!(read(Some(&[]), Some(3), "title"), vec![3]);
    }

    /// The words narrow a list to the tasks [`crate::query::list`] finds with them, on every face, and the
    /// pinned task is let in beside those. What holds the pin without words holds it with them.
    #[test]
    fn a_task_list_is_narrowed_to_words_with_the_pinned_task_first() {
        let e = search_store();
        let every = Filter::default();
        let worded = |words, pin| TaskQuery { text: Some(words), ..narrowed(&every, None, pin, "created") };
        let ids = |q: &TaskQuery| {
            let page = list_task_ids(e.conn(), q).unwrap();
            assert_eq!(page.total_matched, page.ids.len(), "the total counts the same tasks");
            page.ids
        };
        let sorted = |mut ids: Vec<i64>| {
            ids.sort();
            ids
        };
        for (words, found) in [
            ("索引", vec![1, 2, 3]),
            ("全文検索", vec![1]),
            ("全文検索 走査", vec![1]),
            ("ここでする 走査", vec![1]),
            ("名前 フェーズ", vec![2]),
            ("索引の期", vec![2]),
            ("ログ.md", vec![2]),
            ("索引 どこにもない", vec![]),
            (" \u{3000}", vec![1, 2, 3]),
        ] {
            assert_eq!(sorted(ids(&worded(words, None))), found, "{words:?}");
            let params = crate::query::ListParams {
                text: Some(words.to_string()),
                sort: "created".to_string(),
                ..Default::default()
            };
            let listed = crate::query::list(e.conn(), crate::reach::Reach::All, params).unwrap();
            assert_eq!(sorted(listed.tasks.iter().map(|t| t.id).collect()), found, "{words:?}: the listing");
        }

        assert_eq!(ids(&worded("走査", Some(2))), vec![2, 1], "let in though the word is not on it");
        assert_eq!(ids(&worded("どこにもない", Some(2))), vec![2]);
        let blank = ids(&worded(" ", Some(2)));
        assert_eq!((blank[0], blank.len()), (2, 3), "blank is no search, and the pin only reorders");
        assert_eq!(ids(&TaskQuery { ids: Some(&[2, 3]), ..worded("走査", None) }), Vec::<i64>::new());
        assert_eq!(ids(&TaskQuery { ids: Some(&[1, 3]), ..worded("走査", None) }), vec![1]);

        let done = Filter::parse("status:done", crate::time::today()).unwrap();
        assert!(ids(&TaskQuery { filter: &done, ..worded("走査", Some(2)) }).is_empty());
        assert_eq!(ids(&TaskQuery { project_id: Some(1), ..worded("走査", Some(3)) }), vec![1]);
        let reach = crate::reach::Reach::binding(1);
        assert_eq!(ids(&TaskQuery { reach, ..worded("走査", Some(3)) }), vec![1]);

        let pages = (0..3).map(|n| TaskQuery { limit: Some(1), offset: Some(n), ..worded("索引", Some(3)) });
        let paged: Vec<i64> = pages
            .flat_map(|q| {
                let page = list_task_ids(e.conn(), &q).unwrap();
                assert_eq!(page.total_matched, 3, "the total counts every match, not the page");
                page.ids
            })
            .collect();
        assert_eq!((paged[0], sorted(paged)), (3, vec![1, 2, 3]), "the pages hold every match once");
    }

    /// Neither slot reaches past the rest of the query: the filter, the project and the reach hold the
    /// pinned task and the found ones alike.
    #[test]
    fn the_filter_the_project_and_the_reach_hold_the_ids_and_the_pin() {
        let e = narrowing_store();
        let every = Filter::default();
        let open = Filter::parse("status:todo", crate::time::today()).unwrap();
        let ids = |q: &TaskQuery| {
            let page = list_task_ids(e.conn(), q).unwrap();
            assert_eq!(page.total_matched, page.ids.len());
            page.ids
        };

        assert_eq!(ids(&narrowed(&open, Some(&[1, 4]), Some(4), "title")), vec![1]);
        for found in [vec![1, 5], vec![1]] {
            let in_project = TaskQuery { project_id: Some(1), ..narrowed(&every, Some(&found), Some(5), "title") };
            assert_eq!(ids(&in_project), vec![1]);
            let reach = crate::reach::Reach::binding(1);
            let in_reach = TaskQuery { reach, ..narrowed(&every, Some(&found), Some(5), "title") };
            assert_eq!(ids(&in_reach), vec![1]);
        }
    }

    /// The span runs over every match and only the matches, whichever column holds the deadline: the page
    /// does not cut it, and `ids`, `text`, `pin`, the filter, the project and the reach narrow it as they do
    /// a list.
    #[test]
    fn the_due_span_covers_every_task_the_query_matches() {
        let e = narrowing_store();
        let today = crate::time::today();
        let day = |n| today + Duration::days(n);
        let start_of = |n| crate::time::local_day_start_utc(day(n)).0;
        let due_on = |id, n| e.put_record("task", id, &[("due_on", text(&day(n).to_string()))]).unwrap();
        let due_at = |id, t| {
            e.put_record("task", id, &[("due_at", text(&crate::time::Timestamp(t).to_rfc3339_z()))]).unwrap()
        };
        let every = Filter::default();
        let span = |q: TaskQuery| due_span(e.conn(), &q).unwrap();
        let of = |ids: &[i64], pin| span(narrowed(&every, Some(ids), pin, "due"));

        assert_eq!(span(narrowed(&every, None, None, "due")), None, "no task has a deadline");

        // Task 1 has none. The two instants are the first and the last second of the reader's day.
        due_at(2, start_of(-3));
        due_on(3, 2);
        due_at(4, start_of(6) - Duration::seconds(1));
        due_on(5, 9);

        assert_eq!(span(narrowed(&every, None, None, "due")), Some((day(-3), day(9))));
        assert_eq!(of(&[3, 5], None), Some((day(2), day(9))), "days alone");
        assert_eq!(of(&[2, 4], None), Some((day(-3), day(5))), "instants alone, on the reader's day");
        assert_eq!(of(&[1, 3], None), Some((day(2), day(2))), "one deadline is both ends");
        assert_eq!(of(&[1], None), None);
        assert_eq!(of(&[], None), None, "nothing found is nothing spanned");
        assert_eq!(of(&[3], Some(4)), Some((day(2), day(5))), "the pinned task counts");
        let worded = |text, pin| span(TaskQuery { text: Some(text), ..narrowed(&every, None, pin, "due") });
        assert_eq!(worded("c", None), Some((day(2), day(2))));
        assert_eq!(worded("c", Some(4)), Some((day(2), day(5))));
        assert_eq!(worded("a", None), None);

        let paged = TaskQuery { limit: Some(1), offset: Some(1), ..narrowed(&every, None, None, "due") };
        assert_eq!(span(paged), Some((day(-3), day(9))), "a page is not what is spanned");
        let open = Filter::parse("status:todo", today).unwrap();
        assert_eq!(span(narrowed(&open, Some(&[3, 4]), None, "due")), Some((day(2), day(2))));
        let in_project = TaskQuery { project_id: Some(1), ..narrowed(&every, None, None, "due") };
        assert_eq!(span(in_project), Some((day(-3), day(5))));
        let in_reach =
            TaskQuery { reach: crate::reach::Reach::binding(1), ..narrowed(&every, None, None, "due") };
        assert_eq!(span(in_reach), Some((day(-3), day(5))));
    }

    /// Each day answers with its own count and its first three, over the days asked for and no others,
    /// whichever column holds the deadline.
    #[test]
    fn each_due_day_has_its_total_and_its_first_three() {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        let today = crate::time::today();
        let day = |n| today + Duration::days(n);
        let start_of = |n| crate::time::local_day_start_utc(day(n)).0;
        let put = |id: i64, col: &str, due: String| {
            let title = format!("t{id:02}");
            let cols = [("title", text(&title)), ("status", text("todo")), ("project_id", text("1")), (col, text(&due))];
            e.put_record("task", id, &cols).unwrap();
        };
        let on = |id, n| put(id, "due_on", day(n).to_string());
        let at = |id, t| put(id, "due_at", crate::time::Timestamp(t).to_rfc3339_z());

        // Day 0 holds five, two of them at its first and its last second; day 1 three; day 3 one.
        at(1, start_of(1) - Duration::seconds(1));
        at(2, start_of(0));
        for id in 3..=5 {
            on(id, 0);
        }
        for id in 6..=8 {
            on(id, 1);
        }
        on(9, 3);
        // Just outside either end, and with no deadline at all.
        at(10, start_of(0) - Duration::seconds(1));
        on(11, -1);
        at(12, start_of(4));
        on(13, 4);
        e.put_record("task", 14, &[("title", text("t14")), ("status", text("todo"))]).unwrap();

        let every = Filter::default();
        let read = |sort| {
            let days = first_tasks_by_due_day(e.conn(), &narrowed(&every, None, None, sort), day(0), day(3));
            days.unwrap().into_iter().map(|d| (d.day, d.total, d.first)).collect::<Vec<_>>()
        };
        assert_eq!(
            read("title"),
            vec![(day(0), 5, vec![1, 2, 3]), (day(1), 3, vec![6, 7, 8]), (day(3), 1, vec![9])]
        );
        assert_eq!(
            read("-title"),
            vec![(day(0), 5, vec![5, 4, 3]), (day(1), 3, vec![8, 7, 6]), (day(3), 1, vec![9])]
        );
    }

    /// The query narrows the count and the named tasks alike, and the pinned task leads its day even from
    /// past the third place.
    #[test]
    fn the_query_narrows_each_due_day_and_the_pinned_task_leads_its_own() {
        let e = narrowing_store();
        let today = crate::time::today();
        for id in 1..=5 {
            e.put_record("task", id, &[("due_on", text(&today.to_string()))]).unwrap();
        }
        let every = Filter::default();
        let read = |q: TaskQuery| {
            let mut days = first_tasks_by_due_day(e.conn(), &q, today, today).unwrap();
            assert!(days.len() <= 1, "one day was asked for");
            days.pop().map(|d| (d.total, d.first))
        };
        let of = |ids: Option<&[i64]>, pin| read(narrowed(&every, ids, pin, "title"));

        assert_eq!(of(None, None), Some((5, vec![1, 2, 3])));
        assert_eq!(of(None, Some(5)), Some((5, vec![5, 1, 2])));
        assert_eq!(of(Some(&[2, 4]), None), Some((2, vec![2, 4])));
        assert_eq!(of(Some(&[1, 2]), Some(4)), Some((3, vec![4, 1, 2])), "let in beside the ids");
        assert_eq!(of(Some(&[]), None), None, "nothing found is nothing due");
        let worded = |text, pin| read(TaskQuery { text: Some(text), ..narrowed(&every, None, pin, "title") });
        assert_eq!(worded("b", None), Some((1, vec![2])));
        assert_eq!(worded("b", Some(4)), Some((2, vec![4, 2])), "let in beside what the word found");
        assert_eq!(worded("z", None), None);
        assert_eq!(worded(" ", Some(5)), Some((5, vec![5, 1, 2])), "blank is no search");

        let open = Filter::parse("status:todo", today).unwrap();
        assert_eq!(read(narrowed(&open, None, Some(4), "title")), Some((4, vec![1, 2, 3])));
        let in_project = TaskQuery { project_id: Some(1), ..narrowed(&every, None, Some(5), "title") };
        assert_eq!(read(in_project), Some((4, vec![1, 2, 3])));
        let in_reach =
            TaskQuery { reach: crate::reach::Reach::binding(1), ..narrowed(&every, None, None, "title") };
        assert_eq!(read(in_reach), Some((4, vec![1, 2, 3])));
        let paged = TaskQuery { limit: Some(1), offset: Some(1), ..narrowed(&every, None, None, "title") };
        assert_eq!(read(paged), Some((5, vec![1, 2, 3])), "a page is not read");
    }

    /// Six weeks are read; a day more is refused rather than cut short.
    #[test]
    fn more_due_days_than_a_grid_draws_are_refused() {
        let e = narrowing_store();
        let every = Filter::default();
        let from = crate::time::today();
        let read = |days| {
            let to = from + Duration::days(days - 1);
            first_tasks_by_due_day(e.conn(), &narrowed(&every, None, None, "due"), from, to)
        };
        assert!(read(DUE_DAYS_MAX).unwrap().is_empty());
        assert!(matches!(
            read(DUE_DAYS_MAX + 1),
            Err(StoreEngineError::TooManyDays { asked: 43, max: 42 })
        ));
    }

    /// A store of project 1's tasks by id and status, with the dependencies between them, each written as
    /// the task and the one it waits on. The later the id, the later the task's `order_key`.
    fn grouped_store(tasks: &[(i64, &str)], dependencies: &[(i64, i64)]) -> StoreEngine {
        let e = StoreEngine::open_in_memory_unchecked().unwrap();
        for (id, status) in tasks {
            let key = format!("k{id:06}");
            let cols = [
                ("title", text("t")),
                ("status", text(status)),
                ("project_id", Value::Integer(1)),
                ("order_key", text(&key)),
            ];
            e.put_record("task", *id, &cols).unwrap();
        }
        for (at, (task, blocker)) in dependencies.iter().enumerate() {
            let cols = [("task_id", Value::Integer(*task)), ("blocked_by_id", Value::Integer(*blocker))];
            e.put_record("task_dependency", at as i64 + 1, &cols).unwrap();
        }
        e
    }

    /// Project 1's grouped page from `offset`, for a query narrowed by `filter`.
    fn grouped(filter: &Filter, offset: usize) -> GroupedQuery<'_> {
        GroupedQuery {
            reach: crate::reach::Reach::All,
            project_id: 1,
            filter,
            ids: None,
            text: None,
            pin: None,
            today: crate::time::today(),
            now: crate::time::Timestamp::now(),
            offset,
        }
    }

    /// The page of project 1's `todo` column.
    fn todo_page(conn: &Connection, q: &GroupedQuery) -> Result<GroupedPage> {
        Ok(board_column_page(conn, q, BoardColumn::Todo)?.page)
    }

    /// The dependencies of a page as pairs, the task and the one it waits on.
    fn pairs(page: &GroupedPage) -> Vec<(i64, i64)> {
        page.dependencies.iter().map(|d| (d.task_id, d.blocked_by_id)).collect()
    }

    /// An instant an hour ahead, as a column holds it.
    fn in_an_hour() -> Value {
        text(&crate::time::Timestamp(crate::time::Timestamp::now().0 + Duration::hours(1)).to_rfc3339_z())
    }

    /// A group branches and joins again below the ready task it stands by, a group under a task in progress
    /// follows the ready ones, and a closed task comes last and is tied to nothing. The board's column
    /// holds the `todo` tasks alone, oldest first.
    #[test]
    fn tied_tasks_follow_the_task_they_wait_on() {
        let e = grouped_store(
            &[
                (27837, "todo"),
                (27865, "todo"),
                (34458, "in_progress"),
                (34459, "todo"),
                (34462, "done"),
                (34463, "todo"),
                (34464, "todo"),
                (34466, "todo"),
                (34467, "todo"),
            ],
            &[
                (34464, 34462),
                (34463, 34464),
                (34467, 34464),
                (34466, 34463),
                (34466, 34467),
                (34459, 34458),
            ],
        );
        e.put_record("task", 27837, &[("start_at", in_an_hour())]).unwrap();
        let every = Filter::default();

        let list = grouped_list_page(e.conn(), &grouped(&every, 0)).unwrap();
        assert_eq!(list.ids, vec![34464, 34467, 34463, 34466, 27865, 34458, 34459, 27837, 34462]);
        let tied = vec![(34463, 34464), (34467, 34464), (34466, 34463), (34466, 34467)];
        assert_eq!(pairs(&list), [tied.clone(), vec![(34459, 34458)]].concat());

        let todo = todo_page(e.conn(), &grouped(&every, 0)).unwrap();
        assert_eq!(todo.ids, vec![27865, 34464, 34463, 34467, 34466, 27837, 34459]);
        assert_eq!(pairs(&todo), tied, "both ends are in the column");
    }

    /// Where a group has several tasks that wait on none, it stands by the ready one, which comes first in it.
    #[test]
    fn a_group_stands_by_its_ready_task() {
        let every = Filter::default();
        let e = grouped_store(
            &[(1, "todo"), (2, "in_progress"), (3, "todo"), (4, "todo"), (5, "blocked")],
            &[(3, 1), (3, 2)],
        );
        let list = grouped_list_page(e.conn(), &grouped(&every, 0)).unwrap();
        assert_eq!(list.ids, vec![4, 1, 2, 3, 5]);

        let e = grouped_store(&[(1, "todo"), (2, "todo"), (3, "todo"), (4, "todo")], &[(3, 1), (3, 2)]);
        e.put_record("task", 1, &[("draft", Value::Integer(1))]).unwrap();
        let todo = todo_page(e.conn(), &grouped(&every, 0)).unwrap();
        assert_eq!(todo.ids, vec![2, 1, 3, 4]);
    }

    /// Each of the reasons a task is not ready puts it below the ready ones, and none takes it off the page.
    #[test]
    fn every_reason_a_task_is_held_back_puts_it_below_the_ready_ones() {
        let mut tasks: Vec<(i64, &str)> = [1, 2, 3, 4, 5, 6, 7, 9].map(|id| (id, "todo")).to_vec();
        tasks.push((8, "in_progress"));
        let e = grouped_store(&tasks, &[(1, 8)]);
        let one = || Value::Integer(1);
        e.put_record("decision", 1, &[("project_id", one()), ("title", text("d")), ("draft", one())]).unwrap();
        e.put_record("decision_task_link", 1, &[("decision_id", one()), ("task_id", Value::Integer(2))]).unwrap();
        let tomorrow = (crate::time::today() + Duration::days(1)).to_string();
        e.put_record("task", 3, &[("start_on", text(&tomorrow))]).unwrap();
        e.put_record("task", 4, &[("start_at", in_an_hour())]).unwrap();
        e.put_record("task", 5, &[("draft", one())]).unwrap();
        e.put_record("dimension", 1, &[("project_id", one()), ("name", text("a")), ("sequential", one())]).unwrap();
        for (id, key) in [(1, "a"), (2, "b")] {
            let cols = [("dimension_id", one()), ("name", text(key)), ("order_key", text(key))];
            e.put_record("dimension_value", id, &cols).unwrap();
        }
        let filed = [("task_id", Value::Integer(9)), ("dimension_id", one()), ("value_id", Value::Integer(2))];
        e.put_record("task_dimension_value", 1, &filed).unwrap();

        for written in ["", "priority:none"] {
            let filter = Filter::parse(written, crate::time::today()).unwrap();
            let todo = todo_page(e.conn(), &grouped(&filter, 0)).unwrap();
            assert_eq!(todo.ids, vec![6, 7, 1, 2, 3, 4, 5, 9], "filter: {written:?}");
        }
        let every = Filter::default();
        let list = grouped_list_page(e.conn(), &grouped(&every, 0)).unwrap();
        assert_eq!(list.ids, vec![7, 6, 9, 8, 1, 5, 4, 3, 2]);
    }

    /// A group longer than a page goes on over the next, and the dependency across the edge is given with both.
    #[test]
    fn a_group_goes_on_over_the_next_page() {
        let tasks: Vec<(i64, &str)> = (1..=60).map(|id| (id, "todo")).collect();
        let chain: Vec<(i64, i64)> = (2..=60).map(|id| (id, id - 1)).collect();
        let e = grouped_store(&tasks, &chain);
        let every = Filter::default();
        for read in [grouped_list_page, todo_page] {
            let page = |offset| read(e.conn(), &grouped(&every, offset)).unwrap();
            let (first, second, past) = (page(0), page(GROUPED_PAGE), page(2 * GROUPED_PAGE));
            assert_eq!(first.ids, (1..=50).collect::<Vec<_>>());
            assert_eq!(pairs(&first), chain[..50], "the last is the one across the edge");
            assert_eq!(second.ids, (51..=60).collect::<Vec<_>>());
            assert_eq!(pairs(&second), chain[49..]);
            assert_eq!(past, GroupedPage::default());
        }
    }

    /// In the `todo` column a person's ready tasks come first, and the AI's and nobody's after them alike. A
    /// task held back is not raised by its assignee, and a group moves with the task it stands by. The other
    /// columns and the list keep their order whoever the tasks are assigned to.
    #[test]
    fn a_persons_ready_tasks_come_first_in_the_todo_column() {
        let e = grouped_store(
            &[
                (1, "todo"),
                (2, "todo"),
                (3, "todo"),
                (4, "todo"),
                (5, "todo"),
                (6, "in_progress"),
                (7, "in_progress"),
                (8, "blocked"),
                (9, "blocked"),
            ],
            &[(2, 4), (5, 6)],
        );
        for (id, kind) in [(1, "ai"), (2, "ai"), (4, "human"), (5, "human"), (7, "human"), (9, "human")] {
            e.put_record("task", id, &[("assignee_kind", text(kind))]).unwrap();
        }
        let every = Filter::default();
        let column = |filter, column| board_column_page(e.conn(), &grouped(filter, 0), column).unwrap().page.ids;
        assert_eq!(column(&every, BoardColumn::Todo), vec![4, 2, 1, 3, 5]);
        assert_eq!(column(&every, BoardColumn::InProgress), vec![6, 7]);
        assert_eq!(column(&every, BoardColumn::Blocked), vec![8, 9]);
        assert_eq!(grouped_list_page(e.conn(), &grouped(&every, 0)).unwrap().ids, vec![4, 2, 3, 1, 9, 8, 7, 6, 5]);

        let filter = Filter::parse("priority:none", crate::time::today()).unwrap();
        assert_eq!(column(&filter, BoardColumn::Todo), vec![4, 1, 3, 2, 5]);
        assert_eq!(column(&filter, BoardColumn::InProgress), vec![6, 7]);
    }

    /// A column says how many tasks it holds, on the page or not, and counts what the query matches.
    #[test]
    fn a_column_counts_every_task_it_holds() {
        let mut tasks: Vec<(i64, &str)> = (1..=60).map(|id| (id, "todo")).collect();
        tasks.extend([(61, "in_progress"), (62, "in_progress"), (63, "blocked"), (64, "done")]);
        let e = grouped_store(&tasks, &[(2, 1)]);
        e.put_record("task", 65, &[
            ("title", text("t")),
            ("status", text("todo")),
            ("project_id", Value::Integer(2)),
            ("order_key", text("a")),
        ])
        .unwrap();
        e.put_record("task", 3, &[("priority", text("high"))]).unwrap();
        let every = Filter::default();
        let read = |q: GroupedQuery, column| {
            let read = board_column_page(e.conn(), &q, column).unwrap();
            (read.page.ids.len(), read.total)
        };
        assert_eq!(read(grouped(&every, 0), BoardColumn::Todo), (50, 60));
        assert_eq!(read(grouped(&every, 50), BoardColumn::Todo), (10, 60));
        assert_eq!(read(grouped(&every, 0), BoardColumn::InProgress), (2, 2));
        assert_eq!(read(grouped(&every, 0), BoardColumn::Blocked), (1, 1));

        let filter = Filter::parse("priority:none", crate::time::today()).unwrap();
        assert_eq!(read(grouped(&filter, 0), BoardColumn::Todo), (50, 59));
        let found = GroupedQuery { ids: Some(&[1, 2, 61]), ..grouped(&every, 0) };
        assert_eq!(read(found, BoardColumn::Todo), (2, 2));
        assert_eq!(read(GroupedQuery { pin: Some(5), ..found }, BoardColumn::Todo), (3, 3), "let in beside them");
        for id in (1..=55).chain([61]) {
            e.put_record("task", id, &[("title", text("worded"))]).unwrap();
        }
        let worded = GroupedQuery { text: Some("worded"), ..grouped(&every, 0) };
        assert_eq!(read(worded, BoardColumn::Todo), (50, 55));
        assert_eq!(read(GroupedQuery { offset: 50, ..worded }, BoardColumn::Todo), (5, 55));
        assert_eq!(read(GroupedQuery { pin: Some(60), ..worded }, BoardColumn::Todo), (50, 56));
        assert_eq!(read(worded, BoardColumn::InProgress), (1, 1));
        assert_eq!(read(worded, BoardColumn::Blocked), (0, 0));
        let elsewhere = GroupedQuery { reach: crate::reach::Reach::binding(2), ..grouped(&every, 0) };
        assert_eq!(read(elsewhere, BoardColumn::Todo), (0, 0), "out of reach");
    }

    /// However many tasks wait on one of the page's, a column gives one of those off the page, and with it
    /// every dependency between two tasks of the page.
    #[test]
    fn a_column_gives_one_dependency_down_off_the_page_for_each_task() {
        let tasks: Vec<(i64, &str)> = (1..=200).map(|id| (id, "todo")).collect();
        let fan: Vec<(i64, i64)> = (2..=200).map(|id| (id, 1)).collect();
        let e = grouped_store(&tasks, &fan);
        let every = Filter::default();
        let page = |offset| todo_page(e.conn(), &grouped(&every, offset)).unwrap();
        assert_eq!(page(0).ids, (1..=50).collect::<Vec<_>>());
        assert_eq!(pairs(&page(0)), fan[..50], "49 on the page, and the first off it");
        assert_eq!(pairs(&page(50)), fan[49..99], "each task's own, going up");
    }

    /// The cards of a column's page name the tasks they wait on with their status, whether those are past
    /// the page or in another column.
    #[test]
    fn a_columns_cards_name_blockers_that_are_not_on_the_page() {
        let mut tasks: Vec<(i64, &str)> = (1..=60).map(|id| (id, "blocked")).collect();
        tasks.extend([(61, "in_progress"), (62, "done")]);
        let e = grouped_store(&tasks, &[(1, 61), (1, 62), (1, 60)]);
        let filter = Filter::parse("priority:none", crate::time::today()).unwrap();
        let page = board_column_page(e.conn(), &grouped(&filter, 0), BoardColumn::Blocked).unwrap().page;
        assert_eq!(page.ids, (1..=50).collect::<Vec<_>>());
        let cards = task_card_rows(e.conn(), &page.ids).unwrap();
        let blockers: Vec<(i64, &str)> = cards[&1].blocked_by.iter().map(|b| (b.id, b.status.as_str())).collect();
        assert_eq!(blockers, vec![(61, "in_progress"), (60, "blocked")]);
    }

    /// The layouts a grouped page is read in.
    const LAYOUTS: [GroupedLayout; 4] = [
        GroupedLayout::List,
        GroupedLayout::Column(BoardColumn::Todo),
        GroupedLayout::Column(BoardColumn::InProgress),
        GroupedLayout::Column(BoardColumn::Blocked),
    ];

    /// Whether a task of this status is one `layout` makes its groups of.
    fn in_groups_of(layout: GroupedLayout, status: &str) -> bool {
        match layout {
            GroupedLayout::List => !matches!(status, "done" | "rejected"),
            GroupedLayout::Column(column) => status == column.status().as_str(),
        }
    }

    /// The order [`grouped_list_page`] and [`board_column_page`] are to give, worked out over the whole
    /// store at once. `drafts` are held back by nothing but being drafts, and `persons` are a person's.
    fn grouped_by_hand(
        tasks: &[(i64, &str)],
        dependencies: &[(i64, i64)],
        drafts: &[i64],
        persons: &[i64],
        layout: GroupedLayout,
    ) -> Vec<i64> {
        let list = layout == GroupedLayout::List;
        let is_open = |status: &str| !matches!(status, "done" | "rejected");
        let status_of: HashMap<i64, &str> = tasks.iter().copied().collect();
        let in_groups = |id: i64| in_groups_of(layout, status_of[&id]);
        let ready = |id: i64| {
            status_of[&id] == "todo"
                && !drafts.contains(&id)
                && !dependencies.iter().any(|&(task, blocker)| task == id && is_open(status_of[&blocker]))
        };
        let standing = |id: i64| match ready(id) {
            false => 2,
            true if !list && persons.contains(&id) => 0,
            true => 1,
        };
        let in_order = |id: i64| if list { -id } else { id };

        // Both are settled by going over the dependencies until nothing moves.
        let ties: Vec<(i64, i64)> =
            dependencies.iter().copied().filter(|&(task, blocker)| in_groups(task) && in_groups(blocker)).collect();
        let members: Vec<i64> = tasks.iter().map(|t| t.0).filter(|&id| in_groups(id)).collect();
        let mut depth: HashMap<i64, usize> = members.iter().map(|&id| (id, 0)).collect();
        while let Some(&(task, blocker)) = ties.iter().find(|(task, blocker)| depth[task] <= depth[blocker]) {
            depth.insert(task, depth[&blocker] + 1);
        }
        let stands = |id: i64| if depth[&id] == 0 { (standing(id), in_order(id)) } else { (2, i64::MAX) };
        let mut place: HashMap<i64, (u8, i64)> = members.iter().map(|&id| (id, stands(id))).collect();
        while let Some(&(a, b)) = ties.iter().find(|(a, b)| place[a] != place[b]) {
            let highest = place[&a].min(place[&b]);
            place.insert(a, highest);
            place.insert(b, highest);
        }

        let mut order = members;
        order.sort_by_key(|&id| (place[&id], depth[&id], standing(id), in_order(id)));
        if list {
            let mut ended: Vec<i64> = tasks.iter().map(|t| t.0).filter(|&id| !in_groups(id)).collect();
            ended.sort_by_key(|&id| in_order(id));
            order.extend(ended);
        }
        order
    }

    /// The dependencies a page of `ids` is to give, out of `ties`, those inside the groups: in the list all
    /// that touch it, in a column those inside it and the first of each task's off it, up and down.
    fn page_dependencies_by_hand(ids: &[i64], ties: &[(i64, i64)], layout: GroupedLayout) -> Vec<(i64, i64)> {
        let on_page = |id: i64| ids.contains(&id);
        let given = |&(at, &(task, blocker)): &(usize, &(i64, i64))| match (on_page(task), on_page(blocker)) {
            (true, true) => true,
            (false, false) => false,
            _ if layout == GroupedLayout::List => true,
            (true, false) => !ties[..at].iter().any(|&(t, b)| t == task && !on_page(b)),
            (false, true) => !ties[..at].iter().any(|&(t, b)| b == blocker && !on_page(t)),
        };
        ties.iter().enumerate().filter(given).map(|(_, tie)| *tie).collect()
    }

    /// Put end to end, the pages hold every task once and in the order worked out over the whole store,
    /// and each page gives its dependencies, however the tasks are tied.
    #[test]
    fn the_grouped_pages_put_end_to_end_are_the_whole_order() {
        let every = Filter::default();
        let mut state: u64 = 1;
        let mut roll = |sides: u64| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) % sides
        };
        for ties in [0, 40, 80, 130, 200] {
            // One status holds most of the tasks, so that its column goes over a page too.
            for most in ["todo", "todo", "in_progress", "blocked"] {
                let statuses = [most, most, most, most, "todo", "in_progress", "blocked", "done", "rejected"];
                let tasks: Vec<(i64, &str)> =
                    (1..=130).map(|id| (id, statuses[roll(statuses.len() as u64) as usize])).collect();
                let drafts: Vec<i64> = (1..=130).filter(|_| roll(8) == 0).collect();
                let persons: Vec<i64> = (1..=130).filter(|_| roll(4) == 0).collect();
                // A task waits only on one ranked before it, so nothing goes round. The rank mixes the ids up.
                let rank = |id: i64| id * 57 % 131;
                let mut dependencies: Vec<(i64, i64)> = Vec::new();
                for _ in 0..ties {
                    let (a, b) = (roll(130) as i64 + 1, roll(130) as i64 + 1);
                    let tie = if rank(a) > rank(b) { (a, b) } else { (b, a) };
                    if a != b && !dependencies.contains(&tie) {
                        dependencies.push(tie);
                    }
                }
                let e = grouped_store(&tasks, &dependencies);
                for id in &drafts {
                    e.put_record("task", *id, &[("draft", Value::Integer(1))]).unwrap();
                }
                for id in &persons {
                    e.put_record("task", *id, &[("assignee_kind", text("human"))]).unwrap();
                }

                for layout in LAYOUTS {
                    let expected = grouped_by_hand(&tasks, &dependencies, &drafts, &persons, layout);
                    let is_tied = |id: i64| in_groups_of(layout, tasks[id as usize - 1].1);
                    let tied: Vec<(i64, i64)> =
                        dependencies.iter().copied().filter(|(a, b)| is_tied(*a) && is_tied(*b)).collect();
                    let mut read = Vec::new();
                    for offset in (0..=130).step_by(GROUPED_PAGE) {
                        let page = grouped_page(e.conn(), &grouped(&every, offset), layout, "test").unwrap();
                        assert!(page.ids.len() <= GROUPED_PAGE);
                        assert_eq!(pairs(&page), page_dependencies_by_hand(&page.ids, &tied, layout));
                        read.extend(page.ids);
                    }
                    assert_eq!(read, expected, "{dependencies:?}");
                }
            }
        }
    }

    /// A query with a filter, with ids, with words or with a pinned task gathers nothing and gives no
    /// dependency: ready, then the other open tasks, then the closed ones.
    #[test]
    fn a_narrowed_page_makes_no_groups() {
        let e = grouped_store(
            &[(1, "todo"), (2, "todo"), (3, "in_progress"), (4, "done"), (5, "todo")],
            &[(2, 1)],
        );
        let today = crate::time::today();
        let list = |q: GroupedQuery| {
            let page = grouped_list_page(e.conn(), &q).unwrap();
            (page.ids.clone(), pairs(&page))
        };
        let todo = |q: GroupedQuery| {
            let page = todo_page(e.conn(), &q).unwrap();
            (page.ids.clone(), pairs(&page))
        };

        let every = Filter::parse("", today).unwrap();
        assert_eq!(list(grouped(&every, 0)), (vec![5, 1, 2, 3, 4], vec![(2, 1)]), "not narrowed");
        assert_eq!(todo(grouped(&every, 0)), (vec![1, 2, 5], vec![(2, 1)]), "not narrowed");

        let filter = Filter::parse("priority:none", today).unwrap();
        assert_eq!(list(grouped(&filter, 0)), (vec![5, 1, 3, 2, 4], vec![]));
        assert_eq!(todo(grouped(&filter, 0)), (vec![1, 5, 2], vec![]));
        assert_eq!(list(grouped(&filter, 3)), (vec![2, 4], vec![]), "paged the same way");

        let found = GroupedQuery { ids: Some(&[1, 2, 4]), ..grouped(&every, 0) };
        assert_eq!(list(found), (vec![1, 2, 4], vec![]));
        assert_eq!(todo(found), (vec![1, 2], vec![]));
        assert_eq!(list(GroupedQuery { ids: Some(&[]), ..found }), (vec![], vec![]), "nothing found");
        assert_eq!(list(GroupedQuery { pin: Some(3), ..found }), (vec![3, 1, 2, 4], vec![]), "let in, and first");
        assert_eq!(todo(GroupedQuery { pin: Some(2), ..grouped(&every, 0) }), (vec![2, 1, 5], vec![]));

        for id in [1, 2, 4] {
            e.put_record("task", id, &[("title", text("worded"))]).unwrap();
        }
        let worded = GroupedQuery { text: Some("worded"), ..grouped(&every, 0) };
        assert_eq!(list(worded), (vec![1, 2, 4], vec![]));
        assert_eq!(todo(worded), (vec![1, 2], vec![]));
        assert_eq!(list(GroupedQuery { pin: Some(3), ..worded }), (vec![3, 1, 2, 4], vec![]), "let in, and first");
        assert_eq!(list(GroupedQuery { text: Some("absent"), ..worded }), (vec![], vec![]), "nothing found");
        let blank = GroupedQuery { text: Some(" \u{3000}"), ..worded };
        assert_eq!(list(blank), (vec![5, 1, 2, 3, 4], vec![(2, 1)]), "blank is no search");
    }

    /// Another project's tasks are on no page, and a reach closed to the project asked for sees nothing.
    #[test]
    fn a_grouped_page_is_one_projects_and_within_reach() {
        let e = grouped_store(&[(1, "todo"), (2, "done"), (3, "todo"), (4, "done")], &[]);
        for id in [3, 4] {
            e.put_record("task", id, &[("project_id", Value::Integer(2))]).unwrap();
        }
        let every = Filter::default();
        let filter = Filter::parse("priority:none", crate::time::today()).unwrap();
        for filter in [&every, &filter] {
            let of = |reach| grouped_list_page(e.conn(), &GroupedQuery { reach, ..grouped(filter, 0) }).unwrap().ids;
            assert_eq!(of(crate::reach::Reach::All), vec![1, 2]);
            assert_eq!(of(crate::reach::Reach::binding(1)), vec![1, 2]);
            assert!(of(crate::reach::Reach::binding(2)).is_empty());
        }
    }

    /// Dependencies that go round, which no write lets in, do not keep the read from ending.
    #[test]
    fn a_grouped_page_ends_where_dependencies_go_round() {
        let tasks = [(1, "todo"), (2, "todo"), (3, "todo"), (4, "todo")];
        let e = grouped_store(&tasks, &[(2, 1), (2, 3), (3, 2)]);
        let every = Filter::default();
        let page = grouped_list_page(e.conn(), &grouped(&every, 0)).unwrap();
        assert_eq!(page.ids[..2], [4, 1]);
    }

    /// The first page costs SQLite about the same work whether the project has four hundred open and closed
    /// tasks or ten thousand of each: no step that finds the tasks reads the project through. The few ready
    /// tasks that are a person's come last in order, where looking for them takes the longest.
    #[test]
    fn a_grouped_page_costs_no_more_in_a_larger_project() {
        use std::sync::atomic::{AtomicU64, Ordering};
        // `open` tasks of one status tied in fours, and `ended` closed ones.
        let steps = |layout: GroupedLayout, open: i64, ended: i64| {
            let status = match layout {
                GroupedLayout::List => "todo",
                GroupedLayout::Column(column) => column.status().as_str(),
            };
            let mut e = StoreEngine::open_in_memory_unchecked().unwrap();
            e.conn()
                .execute_batch(&format!(
                    "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {all})
                     INSERT INTO task (id, title, project_id, status, order_key, assignee_kind)
                     SELECT i, 't', 1, CASE WHEN i <= {open} THEN '{status}' ELSE 'done' END, printf('k%09d', i),
                         CASE WHEN i <= {open} AND i > {open} - 20 THEN 'human' END
                     FROM n;
                     INSERT INTO task_dependency (task_id, blocked_by_id)
                     SELECT id, id - 1 FROM task WHERE status = '{status}' AND id % 4 <> 1;",
                    all = open + ended,
                ))
                .unwrap();
            let taken = std::sync::Arc::new(AtomicU64::new(0));
            let count = taken.clone();
            let each = move || {
                count.fetch_add(1, Ordering::Relaxed);
                false
            };
            e.conn_mut().progress_handler(1, Some(each)).unwrap();
            let every = Filter::default();
            grouped_page(e.conn(), &grouped(&every, 0), layout, "test").unwrap();
            taken.load(Ordering::Relaxed)
        };
        for layout in LAYOUTS {
            for (small, large) in [((400, 400), (10_000, 10_000)), ((8, 200), (8, 10_000))] {
                let (few, many) = (steps(layout, small.0, small.1), steps(layout, large.0, large.1));
                assert!(few > 0, "the steps are counted");
                assert!(many <= few + few / 5, "{small:?} took {few} steps and {large:?} took {many}");
            }
        }
    }

    /// `due:any` sorted by `due` pages through the tasks that have a deadline, earliest first.
    #[test]
    fn tasks_with_a_deadline_are_paged_in_due_order() {
        let e = narrowing_store();
        let today = crate::time::today();
        let at = crate::time::local_day_start_utc(today).to_rfc3339_z();
        e.put_record("task", 2, &[("due_on", text(&(today + Duration::days(1)).to_string()))]).unwrap();
        e.put_record("task", 3, &[("due_at", text(&at))]).unwrap();
        e.put_record("task", 5, &[("due_on", text(&(today - Duration::days(1)).to_string()))]).unwrap();
        let dated = Filter::parse("due:any", today).unwrap();
        let page = |offset| {
            let q = TaskQuery { limit: Some(2), offset: Some(offset), ..narrowed(&dated, None, None, "due") };
            let page = list_task_ids(e.conn(), &q).unwrap();
            assert_eq!(page.total_matched, 3);
            page.ids
        };
        assert_eq!((page(0), page(2)), (vec![5, 3], vec![2]));
    }

    /// The pinned task leads the first page and is not met again on a later one.
    #[test]
    fn the_pinned_task_is_on_the_first_page_only() {
        let e = narrowing_store();
        let every = Filter::default();
        let page = |offset| {
            let q = TaskQuery {
                limit: Some(2),
                offset: Some(offset),
                ..narrowed(&every, Some(&[1, 2, 3, 4]), Some(3), "title")
            };
            let page = list_task_ids(e.conn(), &q).unwrap();
            assert_eq!(page.total_matched, 4);
            page.ids
        };
        assert_eq!((page(0), page(2)), (vec![3, 1], vec![2, 4]));
    }

    /// More ids than SQLite takes variables in one statement (32,766) are read all the same.
    #[test]
    fn more_ids_than_sqlite_takes_variables_are_read() {
        let e = narrowing_store();
        let every = Filter::default();
        let found: Vec<i64> = (2..=40_000).collect();
        let page = list_task_ids(e.conn(), &narrowed(&every, Some(&found), Some(1), "-title")).unwrap();
        assert_eq!((page.total_matched, page.ids), (5, vec![1, 5, 4, 3, 2]));
    }

    /// `premise_change_since` (`AMB-D-366`): a missing task is `None`; an added blocker/decision that
    /// still bears on readiness and postdates the status clock is flagged; a done blocker, a settled
    /// decision, and any premise that predates the clock are not; and a task never stamped reports no
    /// change rather than erroring. Timestamps are stamped to fixed instants so second-resolution
    /// wall-clock ties cannot make the ordering flaky.
    #[test]
    fn premise_change_since_flags_post_status_readiness_relevant_additions_only() {
        use crate::model::TaskStatus;
        use crate::ops::{decision, dependency, task};
        use crate::ops::test_support::{mk_project, mk_task_in};

        let engine = StoreEngine::open_in_memory().unwrap();
        let tx = engine.write().unwrap();
        let pid = mk_project(&tx, "amenbo 開発");
        let held = mk_task_in(&tx, "held", Some(pid));

        // A task that does not exist has no answer.
        assert!(premise_change_since(tx.conn(), 9999).unwrap().is_none());
        // Nothing pinned on yet → no change.
        assert!(!premise_change_since(tx.conn(), held).unwrap().unwrap().any());

        // Anchor the status clock in the past so every premise added below is unambiguously after it.
        tx.set_field("task", held, "status_changed_at", text("2020-01-01T00:00:00Z")).unwrap();

        // An open blocker added after — a premise that silently dropped ready. Flagged.
        let blk = mk_task_in(&tx, "blocker", Some(pid));
        dependency::add(&tx, held, blk, None).unwrap();
        // A blocker added after but already done — never blocked, so not a premise change.
        let done_blk = mk_task_in(&tx, "done blocker", Some(pid));
        dependency::add(&tx, held, done_blk, None).unwrap();
        task::set_status(&tx, done_blk, TaskStatus::Done, crate::model::ActorKind::Ai).unwrap();

        // A proposed (unsettled) decision linked after — flagged.
        let d_open =
            decision::add(&tx, decision::NewDecision { title: "未採択".into(), body: String::new(), project_id: pid, made_in: None, proposed_by: None }).unwrap();
        decision::link(&tx, d_open.id, held).unwrap();
        // An accepted decision linked after — a settled ground never blocks, so not a premise change.
        let d_settled =
            decision::add(&tx, decision::NewDecision { title: "採択済み".into(), body: String::new(), project_id: pid, made_in: None, proposed_by: None }).unwrap();
        decision::finish_writing(&tx, d_settled.id, None, crate::model::ActorKind::Ai).unwrap();
        decision::link(&tx, d_settled.id, held).unwrap();

        let got = premise_change_since(tx.conn(), held).unwrap().unwrap();
        assert!(got.any());
        assert_eq!(got.added_blockers.iter().map(|(id, _)| *id).collect::<Vec<_>>(), vec![blk]);
        assert_eq!(got.added_decisions.iter().map(|(id, _)| *id).collect::<Vec<_>>(), vec![d_open.id]);
        // `d_open`'s own status clock also postdates the reservation, but a decision that arrived after it
        // is the link it is — reported once, on the axis that saw it first.
        assert!(got.reopened_decisions.is_empty());

        // Move the clock past every premise → the same additions now predate it → nothing flagged.
        tx.set_field("task", held, "status_changed_at", text("2999-01-01T00:00:00Z")).unwrap();
        assert!(!premise_change_since(tx.conn(), held).unwrap().unwrap().any());

        // A store predating the column (no stamp) has no instant to compare against → no change, not an error.
        tx.set_field("task", held, "status_changed_at", Value::Null).unwrap();
        assert!(!premise_change_since(tx.conn(), held).unwrap().unwrap().any());
    }

    /// `task_dependencies` names the tasks on both ends with their status, ended ones included, in the
    /// order the dependencies were made, and only the direct ones — while `task_detail` over the same
    /// store still lists the open ones alone. A task tied to nothing has two empty lists, and a task that
    /// does not exist is `not_found`.
    #[test]
    fn task_dependencies_keeps_ended_tasks_that_task_detail_leaves_out() {
        use crate::model::{ActorKind, TaskStatus};
        use crate::ops::{dependency, task};
        use crate::ops::test_support::{mk_project, mk_task_in};

        let engine = StoreEngine::open_in_memory().unwrap();
        let tx = engine.write().unwrap();
        let pid = mk_project(&tx, "amenbo 開発");
        let mk = |title: &str| mk_task_in(&tx, title, Some(pid));

        let (before_done, before_open, before_rejected) = (mk("先行・完了"), mk("先行・未完了"), mk("先行・却下"));
        let held = mk("中央");
        let (after_rejected, after_open, after_done) = (mk("後続・却下"), mk("後続・未完了"), mk("後続・完了"));
        let (far_before, far_after, alone) = (mk("先行の先行"), mk("後続の後続"), mk("つながり無し"));

        // Made in an order that is not the tasks' own id order, so the two cannot be confused.
        for blocker in [before_rejected, before_done, before_open] {
            dependency::add(&tx, held, blocker, None).unwrap();
        }
        for dependent in [after_done, after_open, after_rejected] {
            dependency::add(&tx, dependent, held, None).unwrap();
        }
        dependency::add(&tx, before_open, far_before, None).unwrap();
        dependency::add(&tx, far_after, after_open, None).unwrap();
        for (id, status) in [
            (before_done, TaskStatus::Done),
            (before_rejected, TaskStatus::Rejected),
            (after_done, TaskStatus::Done),
            (after_rejected, TaskStatus::Rejected),
        ] {
            task::set_status(&tx, id, status, ActorKind::Ai).unwrap();
        }

        let got = crate::query::task_dependencies(tx.conn(), held).unwrap();
        let listed = |tasks: &[crate::view::LinkedTaskRef]| {
            tasks.iter().map(|t| (t.id, t.name.clone(), t.status)).collect::<Vec<_>>()
        };
        assert_eq!(
            listed(&got.blockers),
            vec![
                (before_rejected, "先行・却下".to_string(), TaskStatus::Rejected),
                (before_done, "先行・完了".to_string(), TaskStatus::Done),
                (before_open, "先行・未完了".to_string(), TaskStatus::Todo),
            ]
        );
        assert_eq!(
            listed(&got.dependents),
            vec![
                (after_done, "後続・完了".to_string(), TaskStatus::Done),
                (after_open, "後続・未完了".to_string(), TaskStatus::Todo),
                (after_rejected, "後続・却下".to_string(), TaskStatus::Rejected),
            ]
        );

        let detail = task_detail(tx.conn(), held).unwrap().unwrap();
        assert_eq!(detail.blocked_by.iter().map(|b| b.id).collect::<Vec<_>>(), vec![before_open]);
        assert_eq!(detail.blocks.iter().map(|(id, _)| *id).collect::<Vec<_>>(), vec![after_open]);

        let none = crate::query::task_dependencies(tx.conn(), alone).unwrap();
        assert!(none.blockers.is_empty() && none.dependents.is_empty());

        let missing = crate::query::task_dependencies(tx.conn(), 9999).unwrap_err();
        assert!(matches!(missing, crate::error::Error::NotFound(_)), "{missing:?}");
    }

    /// `task_card_rows` reads a page of cards in one query per part, and each card it gives back is the
    /// card `task_card_row` gives for that id alone — placement, blockers in dependency order, decisions in
    /// link order split by settlement, the comment count, the values waited on and every value the task has
    /// on an axis. An id no row carries has no entry, and an empty set reads nothing.
    #[test]
    fn task_card_rows_reads_each_card_the_way_a_single_read_does() {
        use crate::model::{ActorKind, DimensionCardinality, DimensionRole, TaskStatus};
        use crate::ops::{comment, decision, dependency, dimension, task};
        use crate::ops::test_support::{mk_project, mk_task_in};

        let engine = StoreEngine::open_in_memory().unwrap();
        let tx = engine.write().unwrap();
        let pid = mk_project(&tx, "amenbo 開発");

        let held = mk_task_in(&tx, "依存も決定もコメントもある", Some(pid));
        let plain = mk_task_in(&tx, "何もない", Some(pid));
        let inbox = mk_task_in(&tx, "未配置", None);

        // Two open blockers drawn in reverse id order, and one that has ended.
        let late = mk_task_in(&tx, "後の依存先", Some(pid));
        let early = mk_task_in(&tx, "先の依存先", Some(pid));
        let ended = mk_task_in(&tx, "終わった依存先", Some(pid));
        dependency::add(&tx, held, late, None).unwrap();
        dependency::add(&tx, held, early, None).unwrap();
        dependency::add(&tx, held, ended, None).unwrap();
        task::set_status(&tx, ended, TaskStatus::Done, ActorKind::Ai).unwrap();
        task::set_status(&tx, late, TaskStatus::Blocked, ActorKind::Ai).unwrap();

        // A settled decision linked first, an unsettled one after.
        let new_decision = |title: &str| {
            decision::add(
                &tx,
                decision::NewDecision { title: title.into(), body: String::new(), project_id: pid, made_in: None, proposed_by: None },
            )
            .unwrap()
            .id
        };
        let settled = new_decision("採択済み");
        decision::finish_writing(&tx, settled, None, ActorKind::Ai).unwrap();
        let open = new_decision("未採択");
        decision::link(&tx, settled, held).unwrap();
        decision::link(&tx, open, held).unwrap();
        decision::link(&tx, open, plain).unwrap();

        comment::add_comment(&tx, held, ActorKind::Human, "一つ目").unwrap();
        comment::add_comment(&tx, held, ActorKind::Ai, "二つ目").unwrap();
        comment::add_comment(&tx, inbox, ActorKind::Human, "未配置へ").unwrap();

        // `held` sits on the second stage of an axis whose stages are waited on.
        let axis = dimension::add(
            &tx,
            pid,
            dimension::NewDimension {
                name: "リリース".into(),
                ordered: true,
                role: DimensionRole::Closable,
                ..dimension::NewDimension::default()
            },
        )
        .unwrap();
        let first = dimension::value_add(&tx, axis.id, "v1", None).unwrap();
        let second = dimension::value_add(&tx, axis.id, "v2", None).unwrap();
        dimension::set(&tx, plain, first.id).unwrap();
        dimension::set(&tx, held, second.id).unwrap();
        dimension::update(&tx, axis.id, None, None, None, None, None, None, None, None, None, Some(true)).unwrap();

        // And it answers a multi-select axis with two values, the later-made one first.
        let area = dimension::add(
            &tx,
            pid,
            dimension::NewDimension {
                name: "領域".into(),
                cardinality: DimensionCardinality::Multi,
                ..dimension::NewDimension::default()
            },
        )
        .unwrap();
        let core = dimension::value_add(&tx, area.id, "core", None).unwrap();
        let gui = dimension::value_add(&tx, area.id, "gui", None).unwrap();
        dimension::set(&tx, held, gui.id).unwrap();
        dimension::set(&tx, held, core.id).unwrap();

        type Face = (
            Option<(i64, Option<String>, String)>,
            Vec<(i64, String, String)>,
            Vec<(i64, Option<String>, Option<String>)>,
            Vec<i64>,
            usize,
            Vec<crate::view::WaitingOnValue>,
            Vec<(i64, i64)>,
            String,
        );
        let face = |r: &TaskCardRow| -> Face {
            let refs = |ds: &[DecisionCardRef]| ds.iter().map(|d| (d.id, d.name.clone(), d.display_ref.clone())).collect();
            (
                r.placement.as_ref().map(|p| (p.project_id, p.project_name.clone(), p.order_key.clone())),
                r.blocked_by.iter().map(|b| (b.id, b.title.clone(), b.status.clone())).collect(),
                refs(&r.linked_decisions),
                r.blocked_by_decisions.iter().map(|d| d.id).collect(),
                r.num_comments,
                r.waiting_on_values.clone(),
                r.dimension_values.clone(),
                r.title.clone(),
            )
        };

        let ids = [held, plain, inbox, 9999];
        let many = task_card_rows(tx.conn(), &ids).unwrap();
        assert_eq!(many.len(), 3, "the missing id has no entry");
        assert!(!many.contains_key(&9999));
        for id in [held, plain, inbox] {
            let one = task_card_row(tx.conn(), id).unwrap().unwrap();
            assert_eq!(face(&many[&id]), face(&one), "card {id} reads the same one at a time");
            let alone = task_dimension_assignments(tx.conn(), id).unwrap();
            assert_eq!(many[&id].dimension_values, alone, "task {id}'s values");
        }

        let card = &many[&held];
        assert_eq!(card.blocked_by.iter().map(|b| b.id).collect::<Vec<_>>(), vec![late, early], "dependency order");
        assert_eq!(
            card.blocked_by.iter().map(|b| b.status.as_str()).collect::<Vec<_>>(),
            vec!["blocked", "todo"],
            "each blocker says where it stands"
        );
        assert_eq!(card.linked_decisions.iter().map(|d| d.id).collect::<Vec<_>>(), vec![settled, open], "link order");
        assert_eq!(card.blocked_by_decisions.iter().map(|d| d.id).collect::<Vec<_>>(), vec![open]);
        assert_eq!(card.num_comments, 2);
        assert_eq!(card.waiting_on_values.iter().map(|w| w.value.as_str()).collect::<Vec<_>>(), vec!["v1"]);
        assert_eq!(
            card.dimension_values,
            vec![(axis.id, second.id), (area.id, gui.id), (area.id, core.id)],
            "every value of a multi-select axis, in the order they were given"
        );
        assert_eq!(many[&plain].dimension_values, vec![(axis.id, first.id)]);
        assert!(many[&inbox].dimension_values.is_empty(), "a task with no values carries none");
        assert!(many[&inbox].placement.is_none(), "an unplaced task has no placement");
        assert_eq!(many[&inbox].num_comments, 1);
        assert_eq!(many[&plain].num_comments, 0);
        assert!(many[&plain].waiting_on_values.is_empty(), "nothing is open before the first stage");

        assert!(task_card_rows(tx.conn(), &[]).unwrap().is_empty());
    }

    /// `comments_since` (`AMB-D-963`): a missing task is `None`; a comment posted after the status clock is
    /// returned oldest first, and one posted before it is not; the judgement reads `posted_at`, so neither
    /// an edit nor a rewritten `created_at` moves a comment across the line (`AMB-D-372`); and a task never
    /// stamped reports none rather than erroring. Instants are pinned so second-resolution ties cannot flake.
    #[test]
    fn comments_since_returns_what_was_posted_after_the_status_began_only() {
        use crate::model::ActorKind;
        use crate::ops::comment;
        use crate::ops::test_support::{mk_project, mk_task_in};

        let engine = StoreEngine::open_in_memory().unwrap();
        let tx = engine.write().unwrap();
        let pid = mk_project(&tx, "amenbo 開発");
        let held = mk_task_in(&tx, "held", Some(pid));
        let other = mk_task_in(&tx, "other", Some(pid));

        assert!(comments_since(tx.conn(), 9999).unwrap().is_none());

        let before = comment::add_comment(&tx, held, ActorKind::Human, "読んでから取った").unwrap();
        tx.set_field("task_comment", before.id, "posted_at", text("2020-01-01T00:00:00Z")).unwrap();
        tx.set_field("task", held, "status_changed_at", text("2020-06-01T00:00:00Z")).unwrap();
        let later = comment::add_comment(&tx, held, ActorKind::Human, "後から付いた").unwrap();
        tx.set_field("task_comment", later.id, "posted_at", text("2020-09-01T00:00:00Z")).unwrap();
        let first = comment::add_comment(&tx, held, ActorKind::Ai, "先に付いた").unwrap();
        tx.set_field("task_comment", first.id, "posted_at", text("2020-07-01T00:00:00Z")).unwrap();
        // Another task's comment never leaks in.
        comment::add_comment(&tx, other, ActorKind::Human, "別のタスク").unwrap();

        let ids = |rows: Vec<CommentRow>| rows.into_iter().map(|r| r.id).collect::<Vec<_>>();
        assert_eq!(ids(comments_since(tx.conn(), held).unwrap().unwrap()), vec![first.id, later.id]);

        // An edit and a rewritten record column leave the posting instant where it was.
        comment::edit_comment(&tx, before.id, "書き直した").unwrap();
        tx.set_field("task_comment", before.id, "created_at", text("2999-01-01T00:00:00Z")).unwrap();
        assert_eq!(ids(comments_since(tx.conn(), held).unwrap().unwrap()), vec![first.id, later.id]);

        // A comment no write and no backfill ever dated reads as predating the status.
        tx.set_field("task_comment", later.id, "posted_at", Value::Null).unwrap();
        assert_eq!(ids(comments_since(tx.conn(), held).unwrap().unwrap()), vec![first.id]);

        // A store predating the status clock has no instant to compare against → none, not an error.
        tx.set_field("task", held, "status_changed_at", Value::Null).unwrap();
        assert!(comments_since(tx.conn(), held).unwrap().unwrap().is_empty());
    }

    /// The reopen axis (`AMB-D-373`): a ground that was settled when the task was reserved, and stopped
    /// being settled since, is a premise change even though its link is older than the reservation — the
    /// comparison is between two intent columns, the decision's status clock and the task's. A decision
    /// whose settlement went away *before* the reservation is not one: the holder took the task knowing it.
    #[test]
    fn premise_change_since_flags_a_ground_that_stopped_being_settled_under_the_holder() {
        use crate::ops::decision;
        use crate::ops::test_support::{mk_project, mk_task_in};

        let engine = StoreEngine::open_in_memory().unwrap();
        let tx = engine.write().unwrap();
        let pid = mk_project(&tx, "amenbo 開発");
        let held = mk_task_in(&tx, "held", Some(pid));

        // Two accepted grounds, both linked long before the reservation.
        let ground = |title: &str| {
            let d = decision::add(
                &tx,
                decision::NewDecision { title: title.into(), body: String::new(), project_id: pid, made_in: None, proposed_by: None },
            )
            .unwrap();
            decision::finish_writing(&tx, d.id, None, crate::model::ActorKind::Ai).unwrap();
            let link = decision::link(&tx, d.id, held).unwrap().0;
            tx.set_field("decision_task_link", link.id, "linked_at", text("2019-01-01T00:00:00Z")).unwrap();
            tx.set_field("decision", d.id, "status_changed_at", text("2019-01-01T00:00:00Z")).unwrap();
            d.id
        };
        let reopened = ground("着手後に開き直る");
        let stayed = ground("採択のまま");

        // The reservation comes after both were settled → nothing has moved.
        tx.set_field("task", held, "status_changed_at", text("2020-01-01T00:00:00Z")).unwrap();
        assert!(!premise_change_since(tx.conn(), held).unwrap().unwrap().any());

        // One is reopened under the holder: the link is untouched, the settlement is what went away.
        decision::reopen(&tx, reopened).unwrap();
        let got = premise_change_since(tx.conn(), held).unwrap().unwrap();
        assert!(got.any());
        assert!(got.added_blockers.is_empty() && got.added_decisions.is_empty(), "no premise was drawn");
        assert_eq!(got.reopened_decisions.iter().map(|(id, _)| *id).collect::<Vec<_>>(), vec![reopened]);

        // A ground reopened *before* the reservation is a premise the holder took the task with.
        tx.set_field("decision", stayed, "draft", Value::Integer(1)).unwrap();
        tx.set_field("decision", stayed, "status_changed_at", text("2019-06-01T00:00:00Z")).unwrap();
        let got = premise_change_since(tx.conn(), held).unwrap().unwrap();
        assert_eq!(got.reopened_decisions.iter().map(|(id, _)| *id).collect::<Vec<_>>(), vec![reopened]);
    }

    /// The other way a ground stops being settled: it is **superseded** under the holder. Nothing on the
    /// premise's own row moves for it — the old side is never rewritten, and being superseded is an edge
    /// and not a status — so the `supersedes` edge's own intent column is what dates it, and the same axis
    /// reports it. A supersession drawn *before* the reservation is not a change, for the reason a reopen
    /// before it is not: the holder took the task with it.
    #[test]
    fn premise_change_since_flags_a_ground_superseded_under_the_holder() {
        use crate::ops::decision;
        use crate::ops::test_support::{mk_project, mk_task_in};

        let engine = StoreEngine::open_in_memory().unwrap();
        let tx = engine.write().unwrap();
        let pid = mk_project(&tx, "amenbo 開発");
        let held = mk_task_in(&tx, "held", Some(pid));

        let mk = |title: &str| {
            decision::add(
                &tx,
                decision::NewDecision { title: title.into(), body: String::new(), project_id: pid, made_in: None, proposed_by: None },
            )
            .unwrap()
            .id
        };
        // An accepted ground, linked and settled long before the reservation — so neither the link's clock
        // nor the decision's own can be what flags it below.
        let ground = mk("置き換えられる前提");
        decision::finish_writing(&tx, ground, None, crate::model::ActorKind::Ai).unwrap();
        let link = decision::link(&tx, ground, held).unwrap().0;
        tx.set_field("decision_task_link", link.id, "linked_at", text("2019-01-01T00:00:00Z")).unwrap();
        tx.set_field("decision", ground, "status_changed_at", text("2019-01-01T00:00:00Z")).unwrap();
        tx.set_field("task", held, "status_changed_at", text("2020-01-01T00:00:00Z")).unwrap();
        assert!(!premise_change_since(tx.conn(), held).unwrap().unwrap().any());

        // Superseded under the holder: `ready` drops, and the axis says why.
        let newer = mk("置き換える方");
        decision::supersede(&tx, newer, ground).unwrap();
        let got = premise_change_since(tx.conn(), held).unwrap().unwrap();
        assert!(got.added_blockers.is_empty() && got.added_decisions.is_empty(), "no premise was drawn");
        assert_eq!(got.reopened_decisions.iter().map(|(id, _)| *id).collect::<Vec<_>>(), vec![ground]);
        assert_eq!(
            decision(tx.conn(), ground).unwrap().unwrap().status_changed_at.map(|t| t.to_rfc3339_z()),
            Some("2019-01-01T00:00:00Z".to_string()),
            "the premise's own clock did not move — the edge is the only thing that dates this",
        );

        // The same edge, backdated to before the reservation: a premise the holder took the task with.
        let edge = decision_edge_id(tx.conn(), newer, ground).unwrap().unwrap();
        tx.set_field("decision_edge", edge, "drawn_at", text("2019-06-01T00:00:00Z")).unwrap();
        assert!(!premise_change_since(tx.conn(), held).unwrap().unwrap().any());

        // An edge from a store that predates the column reads as older than any reservation, and stays quiet
        // rather than warning on every superseded ground at once.
        tx.set_field("decision_edge", edge, "drawn_at", Value::Null).unwrap();
        assert!(!premise_change_since(tx.conn(), held).unwrap().unwrap().any());
    }

    /// Several terms are ANDed, and each is free to land on a **different** face of the same decision
    /// (`AMB-D-450`) — the reading a search box needs, since the filter grammar splits on whitespace and
    /// cannot carry more than one word.
    #[test]
    fn every_term_must_land_on_the_decision_but_not_on_one_face() {
        let e = StoreEngine::open_in_memory().unwrap();
        // One transaction, because a record is created field by field: its reference columns hold their
        // default until the field that fills them lands, and only a transaction defers the check that long.
        let tx = e.transaction().unwrap();
        e.put_record("project", 1, &[("name", text("PJ"))]).unwrap();
        let mk = |id: i64, title: &str, body: &str| {
            e.put_record(
                "decision",
                id,
                &[("project_id", Value::Integer(1)), ("title", text(title)), ("body", text(body))],
            )
            .unwrap();
        };
        mk(1, "索引の設計", "走査の経路も持つ");
        mk(2, "索引の設計", "別の話");
        mk(3, "索引の設計", "無関係");
        e.put_record("decision_comment", 7, &[("decision_id", Value::Integer(2)), ("text", text("走査の経路"))])
            .unwrap();
        tx.commit().unwrap();

        let ids = |q: &str| decisions_matching_text(e.conn(), &search::terms(q)).unwrap();
        assert_eq!(ids("索引"), vec![1, 2, 3], "one term, one face");
        assert_eq!(ids("索引 走査"), vec![1, 2], "the second term may land on the body or on a comment");
        assert_eq!(ids("索引 走査 別の話"), vec![2], "three terms, three faces of one decision");
        assert!(ids("索引 存在しない語").is_empty());
        assert_eq!(ids("   "), vec![1, 2, 3], "no term is no constraint");
    }

    /// When the fixture's decision was accepted. Named rather than inlined because the day-granularity
    /// filters are asserted against the day *this instant falls on where the test runs*, which is the
    /// same reading the filter makes — an instant compared against a hard-coded day would pass in one
    /// zone and fail in another.
    const DECIDED_AT: &str = "2026-07-05T00:00:00Z";

    /// A store the hit-level search reads: one word written on every face there is — a task's title and
    /// notes, a comment on it, a decision's title, a label another task was placed on, and the name of a
    /// file attached to that task — plus one task in another project, for the reach.
    fn search_store() -> StoreEngine {
        let e = StoreEngine::open_in_memory().unwrap();
        let tx = e.transaction().unwrap();
        let at = |t: &str| ("updated_at", text(t));
        // The status is written out because the filter reads it: a record raised field by field holds the
        // column's default until something fills it.
        let todo = || ("status", text("todo"));
        e.put_record("project", 1, &[("name", text("PJ"))]).unwrap();
        e.put_record("project", 2, &[("name", text("別 PJ"))]).unwrap();
        e.put_record(
            "task",
            1,
            &[
                ("project_id", Value::Integer(1)),
                ("title", text("全文検索の索引")),
                todo(),
                ("notes", text("索引は走査の経路も持つ")),
                at("2026-07-01T00:00:00Z"),
            ],
        )
        .unwrap();
        e.put_record(
            "task",
            2,
            &[("project_id", Value::Integer(1)), ("title", text("名前で引く")),
                todo(), at("2026-07-02T00:00:00Z")],
        )
        .unwrap();
        e.put_record(
            "task",
            3,
            &[("project_id", Value::Integer(2)), ("title", text("索引を別 PJ で")),
                todo(), at("2026-07-09T00:00:00Z")],
        )
        .unwrap();
        e.put_record(
            "task_comment",
            5,
            &[
                ("task_id", Value::Integer(1)),
                ("text", text("索引の話をここでする")),
                ("created_at", text("2026-07-03T00:00:00Z")),
            ],
        )
        .unwrap();
        // Status and acceptance instant are written out for the reason the tasks' status is: the decision
        // grammar reads them, and a record raised field by field holds the column's default until
        // something fills it.
        e.put_record(
            "decision",
            1,
            &[
                ("project_id", Value::Integer(1)),
                ("title", text("索引を退役させる")),
                ("body", text("読み手がいない")),
                ("status", text("decided")),
                ("decided_at", text(DECIDED_AT)),
                at("2026-07-05T00:00:00Z"),
            ],
        )
        .unwrap();
        e.put_record(
            "dimension",
            1,
            &[("project_id", Value::Integer(1)), ("name", text("フェーズ")), at("2026-07-04T00:00:00Z")],
        )
        .unwrap();
        e.put_record(
            "dimension_value",
            1,
            &[("dimension_id", Value::Integer(1)), ("name", text("索引の期")), at("2026-07-04T00:00:00Z")],
        )
        .unwrap();
        e.put_record(
            "task_dimension_value",
            1,
            &[
                ("task_id", Value::Integer(2)),
                ("dimension_id", Value::Integer(1)),
                ("value_id", Value::Integer(1)),
            ],
        )
        .unwrap();
        e.put_record(
            "attachment",
            1,
            &[
                ("target_type", text("task")),
                ("target_id", Value::Integer(2)),
                ("kind", text("blob")),
                ("filename", text("索引ログ.md")),
                at("2026-07-06T00:00:00Z"),
            ],
        )
        .unwrap();
        tx.commit().unwrap();
        e
    }

    /// One hit, as these tests read it: the face, whose it is, and the comment it sits on if any.
    fn line(h: &SearchHitRow) -> String {
        let owner = if h.owner_kind == search::DATASET_TASK {
            crate::idref::task(h.owner_id)
        } else {
            crate::idref::decision(h.owner_id)
        };
        match h.comment_id {
            Some(c) => format!("{:?} {owner} #{c}", h.face),
            None => format!("{:?} {owner}", h.face),
        }
    }

    /// A search of the fixture, inside the bound project, with everything but the words left at its
    /// default — the base every case below narrows from (`SearchQuery { .., ..ask(&terms) }`).
    fn ask(terms: &[String]) -> SearchQuery<'_> {
        SearchQuery {
            reach: crate::reach::Reach::binding(1),
            terms,
            project_id: None,
            filter: None,
            today: crate::time::today(),
            now: crate::time::Timestamp::now(),
            kind: None,
            face: None,
            sort: crate::query::SearchSort::Face,
            limit: None,
            offset: 0,
        }
    }

    /// A narrowing read in one grammar or the other — what the entry point hands the read once the
    /// caller has named the side (`AMB-D-563`). Neither expression here carries a `project:`, so neither
    /// needs the resolve step the entry point runs.
    fn task_narrowing(expr: &str, today: NaiveDate) -> crate::query::SearchNarrowing {
        crate::query::SearchNarrowing::Task(Filter::parse(expr, today).unwrap())
    }

    fn decision_narrowing(expr: &str, today: NaiveDate) -> crate::query::SearchNarrowing {
        crate::query::SearchNarrowing::Decision(
            crate::query::DecisionFilter::parse(expr, today).unwrap(),
        )
    }

    /// The total, and the hits in the order they come back.
    fn found(e: &StoreEngine, q: &SearchQuery) -> (usize, Vec<String>) {
        let page = search_hits(e.conn(), q).unwrap();
        (page.total_matched, page.hits.iter().map(line).collect())
    }

    /// A hit is one **place** a word is written, and every face the index carries is one: the record's own
    /// title and body, a comment on it, a label the task was placed on, and the name of something attached
    /// to it. The default order is the face first, and the newest first inside a face (`AMB-D-449`).
    #[test]
    fn a_hit_names_the_face_it_landed_on_and_whose_it_is() {
        let e = search_store();
        let t = search::terms("索引");
        let (total, hits) = found(&e, &ask(&t));
        assert_eq!(
            hits,
            vec![
                // Two titles, the newer first.
                "Title AMB-D-1",
                "Title AMB-T-1",
                "Body AMB-T-1",
                "Comment AMB-T-1 #5",
                "Label AMB-T-2",
                "Attachment AMB-T-2",
            ]
        );
        assert_eq!(total, hits.len(), "the total counts the same hits when nothing is paged off");
    }

    /// The hit carries the text it landed in, as it was written — the snippet is cut from this, and the
    /// index's folded copy never comes back out.
    #[test]
    fn a_hit_carries_the_text_the_person_wrote() {
        let e = search_store();
        let t = search::terms("ＡＩ 索引");
        assert!(
            search_hits(e.conn(), &ask(&t)).unwrap().hits.is_empty(),
            "a word nobody wrote holds the record back"
        );

        let t = search::terms("索引ログ");
        let page = search_hits(e.conn(), &ask(&t)).unwrap();
        assert_eq!(page.hits[0].text, "索引ログ.md", "the attachment's own name, whichever column holds it");
    }

    /// Every term has to land on the **record** — the rule the list filters match by, so the two mouths
    /// cannot disagree about whether a word reaches a record — while a face is shown for carrying *any* of
    /// them, which is what makes the answer "here is where each word is written".
    #[test]
    fn the_terms_are_anded_over_the_record_and_a_face_shows_any_of_them() {
        let e = search_store();
        let t = search::terms("索引 走査");
        assert_eq!(
            found(&e, &ask(&t)).1,
            vec!["Title AMB-T-1", "Body AMB-T-1", "Comment AMB-T-1 #5"],
            "the decision carries only one of the two words, so none of its faces is a place"
        );
        let t = search::terms("索引 存在しない語");
        assert!(found(&e, &ask(&t)).1.is_empty(), "a word nothing carries empties the answer");
    }

    /// Three words and more are the same AND as two. Each count from three to ten is asked on both sides at
    /// once and on each side alone, since what a statement spells out grows with the words and with the
    /// sides it builds — and three words over both sides used to be past SQLite's ceiling, failing the
    /// whole search with "VIEWs and/or subqueries nested too deep".
    #[test]
    fn three_to_ten_terms_are_anded_over_the_record_as_two_are() {
        use crate::query::SearchKind;
        let e = search_store();
        // Every word below is on the first task — some in its title, some in its notes, some only in its comment
        // — and both paths are taken: two characters and fewer is a scan, three and more the index.
        let words = ["索引", "全文", "走査", "経路", "話", "ここ", "全文検索", "持つ", "する", "の"];
        for n in 3..=words.len() {
            let t = search::terms(&words[..n].join(" "));
            assert_eq!(t.len(), n, "{n} words reach the read as {n} terms");
            let (total, hits) = found(&e, &ask(&t));
            assert_eq!(
                hits,
                vec!["Title AMB-T-1", "Body AMB-T-1", "Comment AMB-T-1 #5"],
                "{n} words: the faces of the one record that carries them all"
            );
            assert_eq!(total, hits.len(), "{n} words: the count reads the same hits");
            let (_, tasks) = found(&e, &SearchQuery { kind: Some(SearchKind::Task), ..ask(&t) });
            assert_eq!(tasks, hits, "{n} words: the task side alone answers the same");
            let (_, decisions) = found(&e, &SearchQuery { kind: Some(SearchKind::Decision), ..ask(&t) });
            assert!(decisions.is_empty(), "{n} words: the decision carries only one of them");

            // One word nothing carries holds every record back, however many the others are.
            let mut missing = words[..n - 1].join(" ");
            missing.push_str(" 存在しない語");
            let t = search::terms(&missing);
            assert!(found(&e, &ask(&t)).1.is_empty(), "{n} words, one of them nowhere: no answer");
        }
    }

    /// The words may each land on a different face — a title, a label, an attachment's name — and the
    /// record still carries them all; each face is then shown for the one it carries.
    #[test]
    fn three_terms_on_three_faces_are_one_record() {
        let e = search_store();
        let t = search::terms("名前 索引の期 ログ");
        assert_eq!(found(&e, &ask(&t)).1, vec!["Title AMB-T-2", "Label AMB-T-2", "Attachment AMB-T-2"]);

        // And on the decision's side, the same: its title and its body between them.
        let t = search::terms("索引 退役 読み手");
        let (_, hits) = found(&e, &ask(&t));
        assert_eq!(hits, vec!["Title AMB-D-1", "Body AMB-D-1"]);
        let decisions = SearchQuery { kind: Some(crate::query::SearchKind::Decision), ..ask(&t) };
        assert_eq!(found(&e, &decisions).1, hits, "the decision side alone answers the same");
    }

    /// `--sort` takes the face's weight off and reads the plain timeline, by the hit's **own** instant: a
    /// comment's posting time, and for anything else when the text it sits in was last written.
    #[test]
    fn the_sort_can_drop_the_faces_weight_for_the_plain_timeline() {
        let e = search_store();
        let t = search::terms("索引");
        let (_, newest) = found(&e, &SearchQuery { sort: crate::query::SearchSort::Newest, ..ask(&t) });
        assert_eq!(
            newest,
            vec![
                "Attachment AMB-T-2",
                "Title AMB-D-1",
                "Label AMB-T-2",
                "Comment AMB-T-1 #5",
                "Title AMB-T-1",
                "Body AMB-T-1",
            ]
        );
        let (_, oldest) = found(&e, &SearchQuery { sort: crate::query::SearchSort::Oldest, ..ask(&t) });
        assert_eq!(oldest.first().unwrap(), "Title AMB-T-1", "the other end of the same line");
        assert_eq!(oldest.len(), newest.len());
    }

    /// The page is cut in SQL, and the total counts what it was cut from — which is what tells a reader
    /// that a default ceiling left something behind.
    #[test]
    fn the_page_is_cut_from_the_hits_and_the_total_counts_them_all() {
        let e = search_store();
        let t = search::terms("索引");
        let (total, page) = found(&e, &SearchQuery { limit: Some(2), offset: 1, ..ask(&t) });
        assert_eq!(total, 6, "the total is of the hits, not of the page");
        assert_eq!(page, vec!["Title AMB-T-1", "Body AMB-T-1"]);
        assert!(found(&e, &SearchQuery { limit: Some(2), offset: 99, ..ask(&t) }).1.is_empty());
    }

    /// The reach is the search's too: a bound project does not answer with another's records, and no
    /// binding reaches everything.
    #[test]
    fn the_reach_narrows_the_hits_to_the_project_it_is_bound_to() {
        let e = search_store();
        let t = search::terms("索引");
        assert!(
            !found(&e, &ask(&t)).1.contains(&"Title AMB-T-3".to_string()),
            "the other project's task is out of a bound reach"
        );
        let all = found(&e, &SearchQuery { reach: crate::reach::Reach::All, ..ask(&t) });
        assert!(all.1.contains(&"Title AMB-T-3".to_string()));
    }

    /// The scope slot narrows on its own, without a reach to carry it — that is what `--project` is, and
    /// it reaches both sides at once (`AMB-D-564`), unlike a filter, which speaks of tasks alone.
    #[test]
    fn the_scope_slot_narrows_both_sides_under_a_reach_that_holds_everything() {
        let e = search_store();
        let t = search::terms("索引");
        let open = SearchQuery { reach: crate::reach::Reach::All, ..ask(&t) };
        let (_, everywhere) = found(&e, &open);
        assert!(everywhere.contains(&"Title AMB-D-1".to_string()));
        assert!(everywhere.contains(&"Title AMB-T-3".to_string()));

        let (_, scoped) = found(&e, &SearchQuery { project_id: Some(1), ..open });
        assert!(!scoped.contains(&"Title AMB-T-3".to_string()), "the other project's task is out");
        assert!(scoped.contains(&"Title AMB-D-1".to_string()), "and this project's decision is in");
    }

    /// `--kind` narrows by which record the words are on, and nothing else: every face of that side is
    /// still in, because where on it the words sit is the other axis's to say.
    #[test]
    fn the_kind_keeps_one_side_whole() {
        let e = search_store();
        let t = search::terms("索引");
        let only = |k| found(&e, &SearchQuery { kind: Some(k), ..ask(&t) }).1;
        assert_eq!(only(crate::query::SearchKind::Decision), vec!["Title AMB-D-1"]);
        assert_eq!(
            only(crate::query::SearchKind::Task),
            vec!["Title AMB-T-1", "Body AMB-T-1", "Comment AMB-T-1 #5", "Label AMB-T-2", "Attachment AMB-T-2"],
            "a task's own faces, its timeline, its labels and what is attached to it"
        );
    }

    /// The face narrows on its own axis, across both sides — and the two ANDed are the product a mixed
    /// `--kind` could not express: the remarks on one side alone (`AMB-D-562`).
    #[test]
    fn the_face_narrows_across_both_sides_and_meets_the_kind_as_a_product() {
        let e = search_store();
        let t = search::terms("索引");
        let asked = |kind, face| found(&e, &SearchQuery { kind, face, ..ask(&t) }).1;
        assert_eq!(
            asked(None, Some(HitFace::Title)),
            vec!["Title AMB-D-1", "Title AMB-T-1"],
            "a face with no side named crosses to the decision, which `--kind comment` never could"
        );
        assert_eq!(asked(None, Some(HitFace::Comment)), vec!["Comment AMB-T-1 #5"]);
        assert_eq!(
            asked(Some(crate::query::SearchKind::Task), Some(HitFace::Comment)),
            vec!["Comment AMB-T-1 #5"],
            "the product of the two: the remarks on tasks"
        );
        assert!(
            asked(Some(crate::query::SearchKind::Decision), Some(HitFace::Comment)).is_empty(),
            "the same product on the other side — askable now, and empty in this fixture"
        );
    }

    /// A narrowing written in the task grammar lands on the task side. What takes the decisions out is
    /// the `kind` the caller had to name to be given that grammar at all (`AMB-D-563`) — never the filter
    /// quietly standing in for one.
    #[test]
    fn a_task_narrowing_lands_on_the_task_side() {
        let e = search_store();
        let t = search::terms("索引");
        let today = crate::time::today();
        let ask_with = |f: &crate::query::SearchNarrowing| {
            found(
                &e,
                &SearchQuery {
                    filter: Some(f),
                    kind: Some(crate::query::SearchKind::Task),
                    ..ask(&t)
                },
            )
            .1
        };
        let none = task_narrowing("status:in_progress", today);
        assert!(
            ask_with(&none).is_empty(),
            "no task is in progress in the fixture, and the decision does not stand in for one"
        );
        let all = task_narrowing("status:todo", today);
        assert_eq!(
            ask_with(&all),
            vec!["Title AMB-T-1", "Body AMB-T-1", "Comment AMB-T-1 #5", "Label AMB-T-2", "Attachment AMB-T-2"],
        );
    }

    /// The other grammar, on the other side: `decision list`'s keys narrow the decision arms, which is
    /// what a search of decisions could not be asked before (`AMB-D-563`). The day-granularity arms are
    /// asserted against the day the fixture's instant falls on *here*, since that is the reading the
    /// filter makes.
    #[test]
    fn a_decision_narrowing_lands_on_the_decision_side() {
        let e = search_store();
        let t = search::terms("索引");
        let today = crate::time::today();
        let ask_with = |expr: &str| {
            let f = decision_narrowing(expr, today);
            found(
                &e,
                &SearchQuery {
                    filter: Some(&f),
                    kind: Some(crate::query::SearchKind::Decision),
                    ..ask(&t)
                },
            )
            .1
        };
        assert_eq!(ask_with("status:decided"), vec!["Title AMB-D-1"]);
        assert!(ask_with("status:rejected").is_empty(), "the fixture's decision was not turned down");
        assert!(ask_with("draft:yes").is_empty(), "the fixture's decision is written to the end");
        assert_eq!(ask_with("draft:no"), vec!["Title AMB-D-1"]);
        assert!(ask_with("superseded:yes").is_empty(), "nothing overturned it");
        assert_eq!(ask_with("superseded:no"), vec!["Title AMB-D-1"]);
        assert_eq!(ask_with("number:1"), vec!["Title AMB-D-1"], "the id is the number");
        assert!(ask_with("number:T-1").is_empty(), "a task-typed number names no decision");
        assert!(ask_with("task:1").is_empty(), "no task links to it in the fixture");

        let decided = crate::time::Timestamp::parse_rfc3339(DECIDED_AT).unwrap().local_date();
        let day = |d: chrono::NaiveDate| d.to_string();
        assert_eq!(ask_with(&format!("decided_after:{}", day(decided))), vec!["Title AMB-D-1"]);
        assert_eq!(ask_with(&format!("decided_before:{}", day(decided))), vec!["Title AMB-D-1"]);
        assert!(
            ask_with(&format!("decided_after:{}", day(decided + Duration::days(1)))).is_empty(),
            "the day it was accepted on is included at each end, and the day after is past it"
        );
        assert!(ask_with(&format!("decided_before:{}", day(decided - Duration::days(1)))).is_empty());
    }

    /// No words is not "no constraint" here, the way it is in a filter: every face of every record is not
    /// an answer to where a word is written.
    #[test]
    fn a_search_with_no_words_is_no_search() {
        let e = search_store();
        let t = search::terms("   ");
        let (total, hits) = found(&e, &ask(&t));
        assert_eq!((total, hits.len()), (0, 0));
    }
}
