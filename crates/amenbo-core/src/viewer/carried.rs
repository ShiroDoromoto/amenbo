//! **What the Viewer's carrier was left holding** (`AMB-D-884`, `AMB-D-583`, ported from the `viewer`
//! plugin the retreat retired).
//!
//! Four numbers and a queue, and none of them means anything without the others. The whole of it is read
//! and written together, because a cursor that moved without the records it read is a stretch of the
//! backlog nothing will ever read again — which was measured: a cursor written ahead of the queue lost a
//! task for good, and no later send went looking for it.
//!
//! **What is read out and what has been told apart are two numbers.** The feed's window is five thousand
//! rows wide and it turns, so a send that cannot land for a day would be read out of the window
//! altogether if the reading waited on it. What is copied out is safe in the queue whether or not it can
//! be sent, so the reading moves at the speed of this machine and nothing else.
//!
//! **Losing the numbers is not damage; losing the queue is.** A carrier that comes back with no memory
//! places the whole backlog, which is what a first run does. The queue is the one thing here that cannot
//! be worked out again — the cursor above it says the backlog was already read that far.

use crate::error::Result;
use crate::store_engine::schema::col;
use rusqlite::OptionalExtension as _;

use crate::store_engine::sql::{Delete, Expr as _, Insert, Pred, Select, Sort, Sql};
use crate::store_engine::{StoreEngine, StoreEngineError};

const VS: col::viewer_send::Cols = col::viewer_send::ALL;
const VP: col::viewer_pending::Cols = col::viewer_pending::ALL;
const VW: col::viewer_switch::Cols = col::viewer_switch::ALL;
const FR: col::feed_reader::Cols = col::feed_reader::ALL;

/// The row this device's memory is, there being one.
const THE_ROW: i64 = 1;

/// The name the carrier reads the change feed under, as a registered reader (`AMB-D-582`): its line in
/// `feed_reader` is where its cursor lives, so the store can see how far it has read.
const AS_A_READER: &str = "viewer";

/// What a carrier that has never sent anything stands at, and what one whose memory was thrown away
/// stands at again. Zero on every number: a backlog version nothing was sent under, a cursor at the
/// beginning, and an ordering this machine has not been told.
///
/// **Zero is "not known" for `seq`, and that is the same thing as a server that has taken nothing.** The
/// two need not be told apart: a turn sent to a server that has taken nothing has nothing behind it to
/// have been dropped, and the answer it comes back with makes the next turn checkable.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Carried {
    /// The backlog version last placed there. Compared for inequality only — a restore winds the store
    /// back and the version with it.
    pub version: i64,
    /// Where to read changes on from. It is the feed's number, not ours.
    ///
    /// **It is kept on the carrier's line among the feed's readers**, not beside the other numbers, so
    /// the store can see how far this reader has read. It is read and written with the rest all the same.
    pub cursor: i64,
    /// The number the server was last left standing at, which is `version` except where that number was
    /// already the one standing there. It is what keeps the server from reading two different turns as
    /// one repeated turn.
    pub placed: i64,
    /// The ordering the server answered with when this carrier last took a turn, which is what the next
    /// turn checks its own answer against.
    pub seq: i64,
    /// The moment the server asked not to be sent to before, as it named one in a `Retry-After`.
    ///
    /// **It is remembered because the process is not.** A wait held in memory is a wait that lasts until
    /// the run ends, which is no wait at all — a server that asked to be left for a minute would be asked
    /// again by the next write, and the one after that.
    pub quiet_until: Option<String>,
    /// How many rows the server's database actually wrote on `spent_on`, as it reported them.
    ///
    /// **Measured rather than worked out.** What an upsert costs turns on whether the key was already
    /// there, so counting from this side would mean keeping a model of that database here, to go stale
    /// the day it changes. The server hands the number over with every write, so it is taken.
    pub spent: i64,
    /// The UTC day that count belongs to. A count carrying another day's date is not today's, which is
    /// the whole of the rollover — there is nothing to reset and nothing to run at midnight.
    pub spent_on: Option<String>,
    /// When this carrier last placed anything — this machine's clock, at the moment a turn came back
    /// having written something. A turn that placed nothing does not move it.
    ///
    /// **It is what a screen says out loud**, and nothing here reads it. A person looking at "the phone is
    /// up to date" has no way to tell that from "nothing has gone out since Tuesday", and the queue's
    /// length cannot tell them either: an empty queue is both.
    pub last_placed_at: Option<String>,
    /// Which build of the Worker the server is: the one setup last placed there, or the one a write was
    /// answered with since, whichever came last.
    ///
    /// **It is remembered because a screen cannot ask.** The server says it on the answer to a write and
    /// nowhere else, and setup knows it only because it is the one that placed the Worker (`AMB-D-1167`).
    /// Zero is "neither has happened yet", not "an old Worker".
    pub build: i64,
    /// Whether the server holds an automation's working rows an older build placed there: `None` is
    /// "not read yet", `Some(false)` "none", `Some(true)` "some".
    ///
    /// **It is read once per server.** Pointing the store at a server it has not sent to throws this row
    /// away ([`forget()`]), so the next server is read anew and no other one is ever read twice. Pressing
    /// setup again at the same server keeps it. The v153 migration sent it back to `None` once, when an
    /// automation's launch rows joined those looked for.
    pub strays: Option<bool>,
    /// Where in the server's ordering a reading of it that stopped part way got to — the `seq` to read on
    /// from, in decimal — so the next turn goes on from there. `None` is "from the beginning".
    ///
    /// **Two readings keep it, one after the other**: the one that looks for those rows while
    /// [`Self::strays`] is `None`, and the one that deletes them once it is `Some(true)`. The first hands
    /// over at the beginning, since it stops at the first row it finds.
    pub strays_read_to: Option<String>,
    /// When the last of those rows was deleted from the server. `None` is "not yet": the deleting goes a
    /// few at a time inside a day's allowance, so it runs across days and this is what says it is done.
    pub strays_gone_at: Option<String>,
    /// How many keys the deleting has read past that stay on the server — every key on the pages behind
    /// [`Self::strays_read_to`] that is not one of those rows. Zero where that reading is at the beginning.
    ///
    /// **It is what the `reread` that ends the deleting is priced by** on a build 4 Worker, which rewrites
    /// every row it holds to send the phones back to the beginning. The reading goes a few pages a turn,
    /// so the count is kept across turns, and it goes back to zero wherever the reading does.
    pub keys_kept: i64,
    /// Whether the deleting got to the end and the `reread` that ends it was held back, because on the
    /// build 4 Worker the server answers as it would cost more than is left of the day. It is what asks
    /// the user to set the Viewer up again ([`super::asks_for_setup_again`]), and it goes once a `reread`
    /// is sent.
    pub reread_waits: bool,
}

/// One record as it waits: the key it is filed under, what happened to it, and — for everything but a
/// delete — the row as it was copied out, in the clear.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub record_key: String,
    pub op: Op,
    pub body: Option<String>,
}

/// What happened to a record. The two words are the server's own, so what is written here is what goes
/// out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Placed,
    Deleted,
}

impl Op {
    pub fn as_str(&self) -> &'static str {
        match self {
            Op::Placed => "put",
            Op::Deleted => "del",
        }
    }

    fn parse(word: &str) -> Option<Op> {
        match word {
            "put" => Some(Op::Placed),
            "del" => Some(Op::Deleted),
            _ => None,
        }
    }
}

/// Where the carrier was left. A store nothing has been sent from answers the default, which is the state
/// a first run is in.
pub fn read(engine: &StoreEngine) -> Result<Carried> {
    read_on(engine.conn())
}

/// [`read()`], on a connection — a write transaction's, for [`set_switched_on`], which rewrites the
/// carrier's line among the readers in the same transaction as the switch.
fn read_on(conn: &rusqlite::Connection) -> Result<Carried> {
    let mut sel = Select::new();
    let (version, placed, seq) = (sel.col(VS.version), sel.col(VS.placed), sel.col(VS.seq));
    let (quiet_until, spent, spent_on, build) =
        (sel.col(VS.quiet_until), sel.col(VS.spent), sel.col(VS.spent_on), sel.col(VS.build));
    let last_placed_at = sel.col(VS.last_placed_at);
    let (strays, strays_read_to, strays_gone_at) =
        (sel.col(VS.strays), sel.col(VS.strays_read_to), sel.col(VS.strays_gone_at));
    let (keys_kept, reread_waits) = (sel.col(VS.keys_kept), sel.col(VS.reread_waits));
    let mut sql = Sql::from(&sel, VS.table);
    sql.push_where(Some(&Pred::eq(VS.id, THE_ROW)));

    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let found = stmt
        .query_row(rusqlite::params_from_iter(sql.params()), |r| {
            Ok(Carried {
                version: version.get(r)?,
                cursor: 0,
                placed: placed.get(r)?,
                seq: seq.get(r)?,
                quiet_until: quiet_until.get(r)?,
                spent: spent.get(r)?,
                spent_on: spent_on.get(r)?,
                last_placed_at: last_placed_at.get(r)?,
                build: build.get(r)?,
                strays: strays.get(r)?.map(|found: i64| found != 0),
                strays_read_to: strays_read_to.get(r)?,
                strays_gone_at: strays_gone_at.get(r)?,
                keys_kept: keys_kept.get(r)?.unwrap_or(0),
                reread_waits: reread_waits.get(r)?.is_some_and(|waits: i64| waits != 0),
            })
        })
        .optional()
        .map_err(StoreEngineError::from)?;
    let mut left = found.unwrap_or_default();
    left.cursor = cursor_on(conn)?;
    Ok(left)
}

/// How far the carrier has read the feed, off its line among the readers. No line is a carrier that has
/// read nothing.
fn cursor_on(conn: &rusqlite::Connection) -> Result<i64> {
    let mut sel = Select::new();
    let cursor = sel.col(FR.cursor);
    let mut sql = Sql::from(&sel, FR.table);
    sql.push_where(Some(&Pred::eq(FR.name, AS_A_READER)));

    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let found: Option<i64> = stmt
        .query_row(rusqlite::params_from_iter(sql.params()), |r| cursor.get(r))
        .optional()
        .map_err(StoreEngineError::from)?;
    Ok(found.unwrap_or(0))
}

/// Whether the carrier reads the feed now, as its line among the readers says it: switched on, and having
/// read something out. One that is off, or has not read anything yet, is one nothing waits for.
///
/// A device with no server never takes a turn, so it never writes a line, and a server stood up anew
/// throws the line away ([`forget()`]) — both read as "not reading".
fn reads_now(conn: &rusqlite::Connection, left: &Carried) -> Result<bool> {
    let has_read_something = left.cursor != 0 || left.version != 0;
    Ok(has_read_something && switched_on_on(conn)?)
}

/// Write the carrier's line among the feed's readers.
fn write_reader_on(conn: &rusqlite::Connection, cursor: i64, reading: bool) -> Result<()> {
    Insert::into(FR.table)
        .set(FR.name, AS_A_READER)
        .set(FR.cursor, cursor)
        .set(FR.reading, i64::from(reading))
        .on_conflict_update(FR.name)
        .sql()
        .execute(conn)
        .map_err(StoreEngineError::from)?;
    Ok(())
}

/// Write where the carrier was left. The whole of it goes at once — there is no writing one of these
/// numbers without the others, and the cursor on the carrier's line among the feed's readers goes in the
/// same transaction as the rest.
pub fn write(engine: &StoreEngine, left: &Carried) -> Result<()> {
    let tx = engine.transaction()?;
    write_on(&tx, left)?;
    tx.commit().map_err(StoreEngineError::from)?;
    Ok(())
}

/// [`write()`], on a connection — inside the caller's transaction, which is what keeps the two tables
/// written together.
fn write_on(conn: &rusqlite::Connection, left: &Carried) -> Result<()> {
    Insert::into(VS.table)
        .set(VS.id, THE_ROW)
        .set(VS.version, left.version)
        .set(VS.placed, left.placed)
        .set(VS.seq, left.seq)
        .set_opt(VS.quiet_until, left.quiet_until.as_deref())
        .set(VS.spent, left.spent)
        .set_opt(VS.spent_on, left.spent_on.as_deref())
        .set_opt(VS.last_placed_at, left.last_placed_at.as_deref())
        .set(VS.build, left.build)
        .set_opt(VS.strays, left.strays.map(i64::from))
        .set_opt(VS.strays_read_to, left.strays_read_to.as_deref())
        .set_opt(VS.strays_gone_at, left.strays_gone_at.as_deref())
        .set(VS.keys_kept, left.keys_kept)
        .set(VS.reread_waits, i64::from(left.reread_waits))
        .on_conflict_update(VS.id)
        .sql()
        .execute(conn)
        .map_err(StoreEngineError::from)?;
    write_reader_on(conn, left.cursor, reads_now(conn, left)?)
}

/// Throw away what the carrier was holding, so the next turn places the whole backlog again.
///
/// **What this remembers is what it sent, not what the server holds**, and the two part company whenever
/// the store is pointed at a server it has not sent to: an empty one behind a memory that says "level"
/// would be handed the next edit and nothing else. So setup runs this when the server it stands up is not
/// the one this store already sent to — a database made just now, a key drawn just now, or another
/// address. Pressing setup again at the same server keeps all of it, the count of what today has spent
/// included, since every row it remembers sending is still up there.
///
/// **Setup runs it under the sending turn** (`super::lock`). A turn writes back the row it read at its
/// start, so a forgetting done while one was running would be put back the moment it wrote.
///
/// The queue goes with the numbers. What waits in it was read out under a cursor this forgets, so keeping
/// it would send the same records twice and place them a second time under the new key besides.
///
/// The count a repair last showed goes too. It says how far apart the two ends were, and a server this
/// store has not sent to is one nobody has been shown anything about.
///
/// So does the carrier's line among the feed's readers: a carrier with no memory has read nothing, and
/// nothing waits for it.
pub fn forget(engine: &StoreEngine) -> Result<()> {
    let tx = engine.transaction()?;
    for sql in [
        Delete::from(VS.table).sql(),
        Delete::from(VP.table).sql(),
        Delete::from(FR.table).filter(Pred::eq(FR.name, AS_A_READER)).sql(),
    ] {
        sql.execute(&tx).map_err(StoreEngineError::from)?;
    }
    super::repair::forget_asked_in(&tx)?;
    tx.commit().map_err(StoreEngineError::from)?;
    Ok(())
}

/// Whether this device carries to the Viewer at all.
///
/// **An absent row is on.** The switch only decides anything once a server exists, and standing one up is
/// the act of asking for this — so a device that has never touched it is one that wants what it set up.
pub fn switched_on(engine: &StoreEngine) -> Result<bool> {
    switched_on_on(engine.conn())
}

/// [`switched_on()`], on a connection.
fn switched_on_on(conn: &rusqlite::Connection) -> Result<bool> {
    let mut sel = Select::new();
    let sending = sel.col(VW.sending);
    let mut sql = Sql::from(&sel, VW.table);
    sql.push_where(Some(&Pred::eq(VW.id, THE_ROW)));

    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let found: Option<i64> = stmt
        .query_row(rusqlite::params_from_iter(sql.params()), |r| sending.get(r))
        .optional()
        .map_err(StoreEngineError::from)?;
    Ok(found.unwrap_or(1) != 0)
}

/// Throw the switch.
///
/// **The queue is left exactly where it is.** Turning the carrying off is not throwing away what has been
/// read out: back on, what was already copied out is placed, and whatever the feed's window dropped in the
/// meantime is taken again whole — which is what the copying already does with a gap, and needs nothing
/// said here.
///
/// **The carrier's line among the feed's readers follows the switch**, in the same transaction: off is a
/// reader nothing waits for, and back on it reads again where it left off.
pub fn set_switched_on(engine: &StoreEngine, sending: bool) -> Result<()> {
    let tx = engine.transaction()?;
    Insert::into(VW.table)
        .set(VW.id, THE_ROW)
        .set(VW.sending, i64::from(sending))
        .on_conflict_update(VW.id)
        .sql()
        .execute(&tx)
        .map_err(StoreEngineError::from)?;
    let left = read_on(&tx)?;
    if left != Carried::default() {
        write_reader_on(&tx, left.cursor, reads_now(&tx, &left)?)?;
    }
    tx.commit().map_err(StoreEngineError::from)?;
    Ok(())
}

/// How many records are waiting.
pub fn waiting(engine: &StoreEngine) -> Result<i64> {
    // The count is asked for on its own rather than as the correlated form `Count` builds, which is an
    // expression to put inside another statement. The table is still the registry's — there is no name
    // spelled here that a rename would leave behind.
    let sql = Sql::new(format!("SELECT COUNT(*) FROM {}", VP.table.to_sql()));
    let mut stmt = engine.conn().prepare(sql.text()).map_err(StoreEngineError::from)?;
    let count: i64 = stmt
        .query_row(rusqlite::params_from_iter(sql.params()), |r| r.get(0))
        .map_err(StoreEngineError::from)?;
    Ok(count)
}

/// How many keys one statement takes off the queue — well under SQLite's cap on the values one
/// statement may carry.
const KEYS_PER_DROP: usize = 500;

/// Put records at the back of the queue, in the order they were read out, **taking off whatever was
/// already waiting under the same key** (`AMB-T-5812`).
///
/// **Only the last version of a record is worth a row on the server.** A version queued behind a newer
/// one is written there and then written over, and a day that cannot send piles those up: one reading
/// already folds the versions it read (`super::send`), but versions read on different turns only meet
/// here. So the older row goes, and the newer one takes its place at the back.
///
/// **The back and not the older row's place**, so that what was read out later still arrives later. A
/// record's newer version can name one read out between the two, and a delete waiting in the queue stays
/// in front of a picture that does not name the record — the picture only takes it off if it holds the
/// record again, which is then the newer word on it.
///
/// Nothing is sending while this runs: the queue is filled and drained within one turn, filled first
/// (`super::lock`), so no front a send has read can move under it.
pub fn enqueue(engine: &StoreEngine, records: &[Waiting]) -> Result<()> {
    if records.is_empty() {
        return Ok(());
    }
    let tx = engine.transaction()?;
    let keys: std::collections::BTreeSet<&str> = records.iter().map(|r| r.record_key.as_str()).collect();
    let keys: Vec<&str> = keys.into_iter().collect();
    for chunk in keys.chunks(KEYS_PER_DROP) {
        Delete::from(VP.table)
            .filter(Pred::is_in(VP.record_key, chunk.iter().copied()))
            .sql()
            .execute(&tx)
            .map_err(StoreEngineError::from)?;
    }
    // Within what is handed in, the last word on a key is the one kept, at the place it was handed in.
    let last: std::collections::BTreeMap<&str, usize> =
        records.iter().enumerate().map(|(at, r)| (r.record_key.as_str(), at)).collect();
    for (at, record) in records.iter().enumerate() {
        if last.get(record.record_key.as_str()) != Some(&at) {
            continue;
        }
        Insert::into(VP.table)
            .set(VP.record_key, record.record_key.as_str())
            .set(VP.op, record.op.as_str())
            .set_opt(VP.body, record.body.as_deref())
            .sql()
            .execute(&tx)
            .map_err(StoreEngineError::from)?;
    }
    tx.commit().map_err(StoreEngineError::from)?;
    Ok(())
}

/// Take every version off the queue that a newer one of the same key waits behind — what [`enqueue`]
/// does for the keys it is handed, done for the whole queue.
///
/// **It is for a queue filled before [`enqueue`] folded**, which can hold a key many times over and would
/// otherwise send each of them until that key moved again. Run before a send reads the front, it leaves a
/// queue already folded as it was.
pub fn fold(engine: &StoreEngine) -> Result<()> {
    let (table, id, key) = (VP.table.to_sql(), VP.id.to_sql(), VP.record_key.to_sql());
    let sql = Sql::new(format!(
        "DELETE FROM {table} WHERE {id} NOT IN (SELECT MAX({id}) FROM {table} GROUP BY {key})"
    ));
    sql.execute(engine.conn()).map_err(StoreEngineError::from)?;
    Ok(())
}

/// Take every record off the queue whose table is one the Viewer is not sent
/// ([`super::send::WITHHELD_FROM_THE_VIEWER`]) or one the store dropped
/// ([`super::send::DROPPED_FROM_THE_STORE`]) — writes and deletes alike, wherever they wait.
///
/// **The cursor is not moved** (`AMB-D-809`): it says how far the feed was read into this queue, and that
/// stays true of what is left. A key is `<table>/<id>`, so a table is matched up to its slash and no
/// further — `automation_run/` is not `automation_run_step/`.
pub fn drop_withheld(engine: &StoreEngine) -> Result<()> {
    let tables = super::send::WITHHELD_FROM_THE_VIEWER.iter().chain(super::send::DROPPED_FROM_THE_STORE);
    let tables = tables.map(|table| {
        Pred::like(VP.record_key, format!("{}/%", crate::store_engine::search::escape_like(table)))
    });
    let Some(withheld) = Pred::any(tables) else {
        return Ok(());
    };
    Delete::from(VP.table)
        .filter(withheld)
        .sql()
        .execute(engine.conn())
        .map_err(StoreEngineError::from)?;
    Ok(())
}

/// The first `how_many` records waiting, oldest first — what one turn takes.
pub fn front(engine: &StoreEngine, how_many: i64) -> Result<Vec<Waiting>> {
    let conn = engine.conn();
    let mut sel = Select::new();
    let (record_key, op, body) = (sel.col(VP.record_key), sel.col(VP.op), sel.col(VP.body));
    let mut sql = Sql::from(&sel, VP.table);
    sql.order_by([Sort::by(VP.id)]);
    sql.limit(how_many);

    let mut stmt = conn.prepare(sql.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql.params()), |r| {
            Ok(Waiting {
                record_key: record_key.get(r)?,
                op: Op::parse(&op.get(r)?).unwrap_or(Op::Placed),
                body: body.get(r)?,
            })
        })
        .map_err(StoreEngineError::from)?;
    let mut waiting = Vec::new();
    for row in rows {
        waiting.push(row.map_err(StoreEngineError::from)?);
    }
    Ok(waiting)
}

/// Drop the first `how_many` records — what a turn does with what the server took.
///
/// **The queue is the mark.** Nothing else records how far a turn got, because a second mark is one that
/// can disagree with the queue, and a mark that disagrees is a record lost.
pub fn drop_front(engine: &StoreEngine, how_many: i64) -> Result<()> {
    if how_many <= 0 {
        return Ok(());
    }
    let conn = engine.conn();
    let mut sel = Select::new();
    let id = sel.col(VP.id);
    let mut oldest = Sql::from(&sel, VP.table);
    oldest.order_by([Sort::by(VP.id)]);
    oldest.limit(how_many);

    let mut stmt = conn.prepare(oldest.text()).map_err(StoreEngineError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(oldest.params()), |r| id.get(r))
        .map_err(StoreEngineError::from)?;
    let mut taken: Vec<i64> = Vec::new();
    for row in rows {
        taken.push(row.map_err(StoreEngineError::from)?);
    }
    if taken.is_empty() {
        return Ok(());
    }
    Delete::from(VP.table)
        .filter(Pred::is_in(VP.id, taken))
        .sql()
        .execute(conn)
        .map_err(StoreEngineError::from)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    /// A store on a scratch base, so the rows land somewhere.
    fn store_at(tag: &str) -> Store {
        let dir = amenbo_scratch::scratch(&format!("viewer-carried-{tag}"));
        std::fs::create_dir_all(&dir).unwrap();
        Store::open_at(crate::config::Paths::at(dir)).unwrap()
    }

    fn placed(key: &str) -> Waiting {
        Waiting {
            record_key: key.to_string(),
            op: Op::Placed,
            body: Some(format!("{{\"id\":\"{key}\"}}")),
        }
    }

    /// A store nothing has been sent from answers the default. That is the state a first run is in, and
    /// it is why losing the numbers costs one whole placement and no correctness.
    #[test]
    fn a_carrier_that_has_sent_nothing_stands_at_the_beginning() {
        let store = store_at("first-run");
        assert_eq!(store.viewer_carried().unwrap(), Carried::default());
        assert_eq!(store.viewer_waiting().unwrap(), 0);
    }

    /// What was written comes back, every number of it. They are written together because none of them
    /// means anything without the others.
    #[test]
    fn what_was_left_is_what_comes_back() {
        let store = store_at("round-trip");
        let left = Carried {
            version: 12_345,
            cursor: 980,
            placed: 12_344,
            seq: 41,
            quiet_until: Some("2026-09-14T09:00:00Z".into()),
            spent: 1_200,
            spent_on: Some("2026-09-14".into()),
            last_placed_at: Some("2026-09-14T09:04:00Z".into()),
            build: 3,
            strays: Some(true),
            strays_read_to: Some("4000".into()),
            strays_gone_at: Some("2026-09-14T10:00:00Z".into()),
            keys_kept: 1_800,
            reread_waits: true,
        };
        store.set_viewer_carried(&left).unwrap();
        assert_eq!(store.viewer_carried().unwrap(), left);

        // Writing again replaces the one row rather than adding a second: there is one carrier here.
        let moved = Carried { cursor: 1_400, quiet_until: None, ..left };
        store.set_viewer_carried(&moved).unwrap();
        assert_eq!(store.viewer_carried().unwrap(), moved);
    }

    /// The queue keeps what was read out, in that order, and a turn takes from the front and drops what
    /// landed. The queue is the mark — nothing else says how far a turn got.
    #[test]
    fn the_queue_is_the_mark_of_how_far_a_turn_got() {
        let store = store_at("queue");
        store
            .enqueue_viewer(&[
                placed("task/1"),
                placed("task/2"),
                Waiting { record_key: "task/3".into(), op: Op::Deleted, body: None },
            ])
            .unwrap();
        assert_eq!(store.viewer_waiting().unwrap(), 3);

        let front = store.viewer_front(2).unwrap();
        assert_eq!(front.iter().map(|w| w.record_key.as_str()).collect::<Vec<_>>(), [
            "task/1", "task/2"
        ]);

        store.drop_viewer_front(2).unwrap();
        assert_eq!(store.viewer_waiting().unwrap(), 1);
        let rest = store.viewer_front(10).unwrap();
        assert_eq!(rest.len(), 1);
        assert_eq!(rest[0].op, Op::Deleted, "a deletion is the key and the word, and carries no row");
        assert_eq!(rest[0].body, None);
    }

    /// **A key waits once, as its last version** (`AMB-T-5812`): a version read out on a later turn takes
    /// the older one off and goes to the back, a delete included, and within one handing the last word on
    /// a key is the one kept.
    #[test]
    fn a_key_waits_once_as_the_last_version_read_out() {
        let store = store_at("fold");
        let put = |key: &str, body: &str| Waiting { record_key: key.into(), op: Op::Placed, body: Some(body.into()) };
        store.enqueue_viewer(&[put("task/1", "v1"), put("task/2", "v1"), put("task/3", "v1")]).unwrap();
        store.enqueue_viewer(&[put("task/1", "v2")]).unwrap();
        store
            .enqueue_viewer(&[
                Waiting { record_key: "task/2".into(), op: Op::Deleted, body: None },
                put("task/4", "v1"),
                put("task/4", "v2"),
            ])
            .unwrap();

        let waiting = store.viewer_front(10).unwrap();
        let read: Vec<(&str, Op, Option<&str>)> =
            waiting.iter().map(|w| (w.record_key.as_str(), w.op, w.body.as_deref())).collect();
        assert_eq!(read, [
            ("task/3", Op::Placed, Some("v1")),
            ("task/1", Op::Placed, Some("v2")),
            ("task/2", Op::Deleted, None),
            ("task/4", Op::Placed, Some("v2")),
        ]);
    }

    /// **A queue filled before folding folds whole** (`AMB-T-5812`): each key keeps its last version, where
    /// that version waits, and a queue with nothing twice is left as it was.
    #[test]
    fn a_queue_filled_before_folding_keeps_each_keys_last_version() {
        let store = store_at("fold-whole");
        let put = |key: &str, body: &str| Waiting { record_key: key.into(), op: Op::Placed, body: Some(body.into()) };
        for record in [put("task/1", "v1"), put("task/2", "v1"), put("task/1", "v2"), put("task/3", "v1")] {
            // One row at a time, the way a queue from before folding was written.
            Insert::into(VP.table)
                .set(VP.record_key, record.record_key.as_str())
                .set(VP.op, record.op.as_str())
                .set_opt(VP.body, record.body.as_deref())
                .sql()
                .execute(store.engine.conn())
                .unwrap();
        }
        assert_eq!(store.viewer_waiting().unwrap(), 4);

        fold(&store.engine).unwrap();
        fold(&store.engine).unwrap();
        let waiting = store.viewer_front(10).unwrap();
        let read: Vec<(&str, Option<&str>)> =
            waiting.iter().map(|w| (w.record_key.as_str(), w.body.as_deref())).collect();
        assert_eq!(read, [("task/2", Some("v1")), ("task/1", Some("v2")), ("task/3", Some("v1"))]);
    }

    /// **What waits for a table the Viewer is not sent is taken off, and nothing else is**: not a table
    /// whose name only starts the same way, not the order of what is left, and not the numbers above the
    /// queue.
    #[test]
    fn a_runs_rows_are_taken_off_the_queue_and_the_rest_stays() {
        let store = store_at("withheld");
        store.set_viewer_carried(&Carried { cursor: 900, version: 12, ..Carried::default() }).unwrap();
        let gone = Waiting { record_key: "automation_run_value/5".into(), op: Op::Deleted, body: None };
        store
            .enqueue_viewer(&[
                placed("automation_run/1"),
                placed("task/1"),
                placed("automation_run_def/2"),
                placed("automation_run_pass/3"),
                placed("automation_runXstep/4"),
                gone,
                placed("automation_run_task/6"),
                placed("automation/7"),
                placed("automation_run_step/8"),
            ])
            .unwrap();

        drop_withheld(&store.engine).unwrap();
        drop_withheld(&store.engine).unwrap();

        let waiting = store.viewer_front(20).unwrap();
        assert_eq!(waiting.iter().map(|w| w.record_key.as_str()).collect::<Vec<_>>(), [
            "task/1",
            "automation_runXstep/4",
            "automation/7"
        ]);
        let left = store.viewer_carried().unwrap();
        assert_eq!((left.cursor, left.version), (900, 12));
    }

    /// Records added later go behind the ones already waiting, however many turns apart they were read
    /// out. Oldest first is what keeps a placement in the order the backlog moved.
    #[test]
    fn what_is_read_out_later_waits_behind_what_was_read_out_first() {
        let store = store_at("order");
        store.enqueue_viewer(&[placed("task/1")]).unwrap();
        store.enqueue_viewer(&[placed("task/2")]).unwrap();
        store.drop_viewer_front(1).unwrap();
        store.enqueue_viewer(&[placed("task/3")]).unwrap();

        let waiting = store.viewer_front(10).unwrap();
        assert_eq!(waiting.iter().map(|w| w.record_key.as_str()).collect::<Vec<_>>(), [
            "task/2", "task/3"
        ]);
    }

    /// Forgetting takes the numbers and the queue together. Keeping the queue would send those records
    /// twice; keeping the numbers would leave a cursor saying the backlog was read past records nothing
    /// holds any more.
    #[test]
    fn forgetting_takes_the_numbers_and_the_queue_together() {
        let store = store_at("forget");
        store.set_viewer_carried(&Carried { cursor: 900, version: 12, ..Carried::default() }).unwrap();
        store.enqueue_viewer(&[placed("task/1"), placed("task/2")]).unwrap();

        store.forget_viewer_carried().unwrap();

        assert_eq!(store.viewer_carried().unwrap(), Carried::default());
        assert_eq!(store.viewer_waiting().unwrap(), 0);
    }

    /// **The carrier's cursor lives on its line among the feed's readers**, and the line says whether it
    /// reads now: not before it has read anything, yes once it has, no while switched off, yes again when
    /// switched back on — and no line at all once its memory is thrown away.
    #[test]
    fn the_carrier_is_a_registered_reader_of_the_feed() {
        let store = store_at("reader");
        let line = || -> Option<(i64, i64)> {
            store
                .engine
                .conn()
                .query_row("SELECT cursor, reading FROM feed_reader WHERE name = ?1", [AS_A_READER], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()
                .unwrap()
        };
        assert_eq!(line(), None, "a carrier that has never written has no line");

        store.set_viewer_carried(&Carried { build: 4, ..Carried::default() }).unwrap();
        assert_eq!(line(), Some((0, 0)), "having read nothing out, nothing waits for it");

        store.set_viewer_carried(&Carried { cursor: 900, version: 12, ..Carried::default() }).unwrap();
        assert_eq!(line(), Some((900, 1)));
        assert_eq!(store.viewer_carried().unwrap().cursor, 900);

        store.set_viewer_switched_on(false).unwrap();
        assert_eq!(line(), Some((900, 0)), "switched off, nothing waits for it");
        store.set_viewer_switched_on(true).unwrap();
        assert_eq!(line(), Some((900, 1)), "back on, it reads where it left off");

        store.forget_viewer_carried().unwrap();
        assert_eq!(line(), None);
        store.set_viewer_switched_on(false).unwrap();
        assert_eq!(line(), None, "the switch writes no line for a carrier with no memory");
    }

    /// Dropping more than is waiting takes what is there and no more, and dropping none is nothing at
    /// all — a turn that landed nothing must not empty the queue.
    #[test]
    fn dropping_takes_only_what_is_waiting() {
        let store = store_at("drop-edges");
        store.enqueue_viewer(&[placed("task/1")]).unwrap();

        store.drop_viewer_front(0).unwrap();
        assert_eq!(store.viewer_waiting().unwrap(), 1, "a turn that landed nothing drops nothing");

        store.drop_viewer_front(5).unwrap();
        assert_eq!(store.viewer_waiting().unwrap(), 0);
        store.drop_viewer_front(5).unwrap();
    }

    /// The two words a record travels under are the server's own, so what is written here is what goes
    /// out — and a word the server does not know cannot be written at all.
    #[test]
    fn a_record_travels_under_the_word_the_server_reads() {
        assert_eq!(Op::Placed.as_str(), "put");
        assert_eq!(Op::Deleted.as_str(), "del");
        assert_eq!(Op::parse("put"), Some(Op::Placed));
        assert_eq!(Op::parse("del"), Some(Op::Deleted));
        assert_eq!(Op::parse("moved"), None);
    }
}
