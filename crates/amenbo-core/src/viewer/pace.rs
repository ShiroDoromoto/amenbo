//! **How fast the Viewer's carrier may go, and when it may not go at all** (`AMB-D-884`, ported from the
//! `viewer` plugin the retreat retired).
//!
//! Both answers come from the far end, and both are remembered ([`super::carried`]). The server says
//! "come back in N seconds" when it cannot answer, and says how many rows each write actually cost; a
//! carrier that forgot either between runs would learn the same lesson on every send.
//!
//! **Neither one stops the copying.** What is read out of the backlog has to keep up with it whatever the
//! network is doing — the feed's window turns, and what is not copied out in time is not copied out at
//! all. Waiting and being out of budget are the sending's business, and the sending is free to fall
//! behind.

use std::time::Duration;

use chrono::{DateTime, NaiveDateTime, Utc};

use super::carried::Carried;

/// What a Cloudflare account on the free plan may write to D1 in a day. It is the number this is measured
/// against, and the one the pause is worked out from.
const ROWS_A_DAY: i64 = 100_000;

/// Where this stops. **The room left over is not slack — it is everything else in the account**: a second
/// database, the same one's own reads-with-writes, whatever the person runs beside this. A carrier that
/// spent the whole allowance would be the reason the rest of their account stopped working, which is not a
/// trade it is entitled to make on their behalf.
///
/// **A paid account is bounded by the same number here**, and this cannot see which plan it is. What that
/// costs is a pause, not a loss: the queue keeps what it could not send, and midnight UTC lifts it. What
/// it buys is that the free plan — where the wall is real — never reaches it.
pub const ROWS_WE_MAY_SPEND_A_DAY: i64 = ROWS_A_DAY * 9 / 10;

/// How long one refusal may hold the carrier. The wait is the server's to name and it is honoured, but a
/// number nothing here produced must not be able to wedge the sending for a week — and an hour is already
/// far past any refusal that clears itself.
pub const LONGEST_QUIET: Duration = Duration::from_secs(60 * 60);

/// The day a spend is counted against.
///
/// **It is UTC because the limit is**: D1's allowance turns over at midnight UTC, so counting against a
/// local day would reset this in the middle of the server's, or hold it past the server's own turnover.
pub fn the_day(now: DateTime<Utc>) -> String {
    now.format("%Y-%m-%d").to_string()
}

/// How many rows the carrier has cost today. A count carrying another day's date is not this day's, and
/// reads as nothing spent — which is the whole of the rollover. There is nothing to reset and nothing to
/// run at midnight.
pub fn spent_today(left: &Carried, now: DateTime<Utc>) -> i64 {
    match left.spent_on.as_deref() {
        Some(day) if day == the_day(now) => left.spent,
        _ => 0,
    }
}

/// Add what one write cost to today's count.
pub fn spend(left: &Carried, rows: i64, now: DateTime<Utc>) -> Carried {
    Carried {
        spent: spent_today(left, now) + rows,
        spent_on: Some(the_day(now)),
        ..left.clone()
    }
}

/// Whether today's allowance is gone.
///
/// **It is asked before a write and never during one.** What a write will cost is not knowable from this
/// side — an upsert onto a key already there costs a different number from one onto a key that is not —
/// so the count can only be read after the fact. Guessing the cost instead would put a model of that
/// database in here, to go stale the day it changes.
///
/// **So asking this alone overshoots by whatever the one request after it costs.** For a placement or a
/// removal that is a few hundred rows at most, against a ceiling that already holds a tenth of the day
/// back. One request is not bounded that way: the `reread` a build 4 Worker is sent rewrites every row
/// the server holds, about two rows written per key, so before that one the sending also asks
/// [`fits_today`] with what it counted ([`super::send`]).
pub fn out_of_budget(left: &Carried, now: DateTime<Utc>) -> bool {
    spent_today(left, now) >= ROWS_WE_MAY_SPEND_A_DAY
}

/// Whether a write that will cost `rows` fits what is left of today's allowance.
///
/// It is for the one request whose cost can be counted beforehand and is not small — the `reread` sent to
/// a build 4 Worker, priced by the keys the server holds. Every other request goes on [`out_of_budget`].
pub fn fits_today(left: &Carried, rows: i64, now: DateTime<Utc>) -> bool {
    spent_today(left, now).saturating_add(rows) <= ROWS_WE_MAY_SPEND_A_DAY
}

/// How much of the quiet the server asked for is left, or `None` when it asked for none or the moment it
/// named has come.
///
/// A mark this build cannot read is no mark: the sending goes ahead, and the server says so again if it
/// meant it.
pub fn quiet(left: &Carried, now: DateTime<Utc>) -> Option<Duration> {
    let until = crate::time::Timestamp::parse_rfc3339(left.quiet_until.as_deref()?)?;
    (until.0 - now).to_std().ok().filter(|left| !left.is_zero())
}

/// **Whether a queue left standing is one nobody is coming back for** — the question a startup asks before
/// it starts a carrier nothing asked for ([`crate::Store::carry_what_was_left_behind`]).
///
/// A carrier is a process, and a process can die between reading the backlog out and placing it. What it
/// leaves is a queue, and the only thing that sets a carrier off is a write — so on a device nobody writes
/// to again, those rows sit there and the phone goes on showing what it had.
///
/// **But a queue standing still is not the same as a queue abandoned**, and the difference is what this
/// answers. Three of the four states here are the queue waiting on purpose:
///
/// - nothing is waiting, which is every device nobody has set the Viewer up on — nothing is ever read out
///   where there is no server, and nothing where the switch is off;
/// - the switch is off, and a queue kept across it is a queue meant to sit there until it comes back on;
/// - the far end asked to be left for a while, or today's allowance is spent. Both lift by themselves, and
///   a carrier started into either would open the store, read the same mark and exit.
///
/// **The turn is not among them**, because the start itself asks it, after this
/// ([`crate::Store::set_the_viewer_off`]): a startup and a write alike start nothing while a carrier holds
/// the turn. **Nor is how lately a startup set one off**, which is asked after this too
/// ([`started_lately`]).
///
/// **And this is a startup's question alone.** A write must set a carrier off whatever the answer here
/// would be: a turn copies the feed out before it sends any of it, and the copying has to keep up with
/// the feed whether the sending can go or not — which is what the head of this file says, and what
/// [`crate::Store::set_the_viewer_off`] is written not to ask about. Whether a carrier is already running
/// is another question, and that one it does ask.
pub fn stuck(waiting: i64, carrying: bool, left: &Carried, now: DateTime<Utc>) -> bool {
    waiting > 0 && carrying && quiet(left, now).is_none() && !out_of_budget(left, now)
}

/// How long a startup leaves between one carrier it sets off and the next
/// ([`crate::Store::carry_what_was_left_behind`]).
///
/// **A queue [`stuck`] answers for stays stuck from one command to the next.** Nothing a read does changes
/// it, so a terminal typing a command a second, or a script looping over reads, set a carrier off on every
/// one of them whenever the turn happened to be free — one process a second, each opening the store to
/// carry the same rows. A carrier started a minute ago has either carried them or met what stops it, and
/// starting another inside that minute only meets the same thing.
///
/// **A write is not held to this** ([`crate::Store::set_the_viewer_off`]): its carrier has the copying to
/// do, and that has to keep up with the feed.
pub const BETWEEN_STARTUP_CARRIERS: Duration = Duration::from_secs(60);

/// Where a startup writes down when it last set a carrier off, `<base>/viewer-startup-carrier.at`.
///
/// **It is a file of its own and not the lock** ([`super::lock`]): nothing is ever written into that one.
/// And it is not a field of [`Carried`], so that a read-only command still writes nothing into the store.
const STARTED_FILE: &str = "viewer-startup-carrier.at";

/// Whether a startup set a carrier off too lately to set another off now.
///
/// A mark in the future is not obeyed: a clock put back would otherwise hold every startup until the clock
/// caught up with it.
pub fn started_lately(last: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    last.and_then(|at| (now - at).to_std().ok()).is_some_and(|since| since < BETWEEN_STARTUP_CARRIERS)
}

/// When a startup last set a carrier off, or `None` when none has or the mark cannot be read — which reads
/// as long enough ago, so a mark gone wrong costs a start and never holds one back.
pub fn last_startup_carrier(paths: &crate::config::Paths) -> Option<DateTime<Utc>> {
    last_startup_carrier_at(&paths.base_dir.join(STARTED_FILE))
}

/// [`last_startup_carrier`], on a named file.
pub fn last_startup_carrier_at(path: &std::path::Path) -> Option<DateTime<Utc>> {
    let text = std::fs::read_to_string(path).ok()?;
    crate::time::Timestamp::parse_rfc3339(text.trim()).map(|at| at.0)
}

/// Write down that a startup is setting a carrier off now.
pub fn mark_startup_carrier(paths: &crate::config::Paths, now: DateTime<Utc>) -> std::io::Result<()> {
    mark_startup_carrier_at(&paths.base_dir.join(STARTED_FILE), now)
}

/// [`mark_startup_carrier`], on a named file.
pub fn mark_startup_carrier_at(path: &std::path::Path, now: DateTime<Utc>) -> std::io::Result<()> {
    std::fs::write(path, crate::time::Timestamp(now).to_rfc3339_z())
}

/// Write down that the carrier is not to send for a while.
pub fn be_quiet_for(left: &Carried, wait: Duration, now: DateTime<Utc>) -> Carried {
    if wait.is_zero() {
        return left.clone();
    }
    let wait = wait.min(LONGEST_QUIET);
    let until = now + chrono::Duration::from_std(wait).unwrap_or(chrono::Duration::zero());
    Carried {
        quiet_until: Some(crate::time::Timestamp(until).to_rfc3339_z()),
        ..left.clone()
    }
}

/// Read a `Retry-After` into how long it asks for, or `None` when it asks for nothing this build can read.
///
/// **HTTP writes it two ways and both arrive here.** A number is seconds from now; a date is the moment to
/// come back at — and reading only the first puts the date itself into a sentence, which is how a refusal
/// comes out saying it has been asked to wait for `Wed, 30 Aug 2026 06:00:00 GMT seconds`.
///
/// A date already past is a wait of nothing, which is still a wait that was asked for: the caller learns
/// that the answer named one, and waits for no time at all.
pub fn the_wait_asked(header: &str, now: DateTime<Utc>) -> Option<Duration> {
    let header = header.trim();
    if header.is_empty() {
        return None;
    }
    if let Ok(seconds) = header.parse::<i64>() {
        return Some(Duration::from_secs(seconds.max(0) as u64));
    }
    let when = http_date(header)?;
    Some((when - now).to_std().unwrap_or(Duration::ZERO))
}

/// A wait as a log line says it, rounded to the second — nobody reading one acts on the milliseconds, and
/// the raw figure puts nine digits in the middle of a sentence.
pub fn the_wait_in_words(wait: Duration) -> String {
    let seconds = wait.as_secs();
    let (minutes, seconds) = (seconds / 60, seconds % 60);
    match (minutes, seconds) {
        (0, s) => format!("{s}s"),
        (m, 0) => format!("{m}m"),
        (m, s) => format!("{m}m{s}s"),
    }
}

/// The moment an HTTP date names. The preferred form is what a server writes today; the two obsolete ones
/// are read as well, because a header is whatever arrives rather than whatever is preferred.
///
/// **The day name in front is dropped rather than checked.** It says nothing the date does not, so a
/// server that writes the wrong one has still named the moment — and refusing to read it would turn a
/// wait that was asked for into a send that goes out anyway.
fn http_date(header: &str) -> Option<DateTime<Utc>> {
    const FORMS: &[&str] = &[
        // IMF-fixdate, the one a server is told to write.
        "%d %b %Y %H:%M:%S GMT",
        // RFC 850, obsolete and still emitted.
        "%d-%b-%y %H:%M:%S GMT",
        // asctime, obsolete and still emitted.
        "%b %e %H:%M:%S %Y",
    ];
    let after_the_day_name = header
        .split_once(", ")
        .map(|(_, rest)| rest)
        .or_else(|| header.split_once(' ').map(|(_, rest)| rest))?;
    FORMS
        .iter()
        .find_map(|form| NaiveDateTime::parse_from_str(after_the_day_name.trim(), form).ok())
        .map(|naive| naive.and_utc())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(when: &str) -> DateTime<Utc> {
        crate::time::Timestamp::parse_rfc3339(when).expect("an instant").0
    }

    fn spent(rows: i64, day: &str) -> Carried {
        Carried { spent: rows, spent_on: Some(day.into()), ..Carried::default() }
    }

    /// The day a spend belongs to is UTC, because the allowance it is measured against turns over at
    /// midnight UTC. A local day would reset this in the middle of the server's own.
    #[test]
    fn a_spend_is_counted_against_the_utc_day() {
        assert_eq!(the_day(at("2026-09-14T23:59:59Z")), "2026-09-14");
        assert_eq!(the_day(at("2026-09-15T00:00:00Z")), "2026-09-15");
    }

    /// A count carrying another day's date reads as nothing spent. That is the whole of the rollover —
    /// nothing resets it, and nothing runs at midnight.
    #[test]
    fn yesterdays_count_is_not_todays() {
        let yesterday = spent(90_000, "2026-09-13");
        assert_eq!(spent_today(&yesterday, at("2026-09-14T00:00:01Z")), 0);
        assert!(!out_of_budget(&yesterday, at("2026-09-14T00:00:01Z")));
        assert!(out_of_budget(&yesterday, at("2026-09-13T23:59:59Z")));
    }

    /// What a write cost is added to today's count, and a write on a new day starts it again.
    #[test]
    fn what_a_write_cost_is_added_to_the_day_it_was_written_on() {
        let after = spend(&spent(1_000, "2026-09-14"), 500, at("2026-09-14T10:00:00Z"));
        assert_eq!((after.spent, after.spent_on.as_deref()), (1_500, Some("2026-09-14")));

        let tomorrow = spend(&after, 500, at("2026-09-15T10:00:00Z"));
        assert_eq!((tomorrow.spent, tomorrow.spent_on.as_deref()), (500, Some("2026-09-15")));
    }

    /// A queue with rows in it, a switch that is on and nothing asking for a wait is a queue whose carrier
    /// is not coming back — which is the one state a startup starts a new one for.
    #[test]
    fn a_queue_left_by_a_carrier_that_died_is_one_to_start_another_for() {
        let now = at("2026-09-14T10:00:00Z");
        assert!(stuck(3, true, &Carried::default(), now));
    }

    /// And the three states that are the queue waiting on purpose. Each is read without starting anything,
    /// which is the whole reason they are asked: a process started into any of them would open the store,
    /// read the same mark and exit.
    #[test]
    fn a_queue_waiting_on_purpose_is_left_where_it_is() {
        let now = at("2026-09-14T10:00:00Z");

        assert!(!stuck(0, true, &Carried::default(), now), "nothing is waiting");
        assert!(!stuck(3, false, &Carried::default(), now), "the switch is off, and the queue keeps");

        let asked_to_wait = be_quiet_for(&Carried::default(), Duration::from_secs(60), now);
        assert!(!stuck(3, true, &asked_to_wait, now), "the server asked to be left for a while");
        // And the moment it named having come, the same queue is one to carry.
        assert!(stuck(3, true, &asked_to_wait, at("2026-09-14T10:02:00Z")));

        let spent_up = spent(ROWS_WE_MAY_SPEND_A_DAY, "2026-09-14");
        assert!(!stuck(3, true, &spent_up, now), "today's allowance is gone");
        assert!(stuck(3, true, &spent_up, at("2026-09-15T00:00:01Z")), "and midnight UTC lifts it");
    }

    /// A startup that set a carrier off a moment ago sets none off now, and one does again once the pause
    /// is over. No mark at all is long enough ago.
    #[test]
    fn a_startup_leaves_a_pause_between_the_carriers_it_sets_off() {
        let now = at("2026-09-14T10:00:00Z");
        let a_pause_ago = now - chrono::Duration::from_std(BETWEEN_STARTUP_CARRIERS).unwrap();
        assert!(!started_lately(None, now), "no startup has set one off yet");
        assert!(started_lately(Some(at("2026-09-14T09:59:59Z")), now));
        assert!(started_lately(Some(now), now));
        assert!(!started_lately(Some(a_pause_ago), now));
    }

    /// A mark ahead of the clock holds nothing back, or a clock put back would hold every startup.
    #[test]
    fn a_mark_ahead_of_the_clock_holds_nothing_back() {
        assert!(!started_lately(Some(at("2026-09-14T11:00:00Z")), at("2026-09-14T10:00:00Z")));
    }

    /// What a startup writes down reads back as the moment it wrote, and a mark that is missing or cannot
    /// be read reads as none.
    #[test]
    fn the_startup_mark_reads_back_what_was_written() {
        let dir = amenbo_scratch::scratch("viewer-startup-carrier-mark");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(STARTED_FILE);
        let _ = std::fs::remove_file(&path);
        assert_eq!(last_startup_carrier_at(&path), None, "no mark yet");

        let now = at("2026-09-14T10:00:00Z");
        mark_startup_carrier_at(&path, now).unwrap();
        assert_eq!(last_startup_carrier_at(&path), Some(now));

        std::fs::write(&path, "not a time").unwrap();
        assert_eq!(last_startup_carrier_at(&path), None, "a mark gone wrong is no mark");
    }

    /// The line is under the whole allowance. What is left over is the rest of the person's own account,
    /// which this is not entitled to spend on their behalf.
    #[test]
    fn the_line_leaves_the_rest_of_the_account_room() {
        const { assert!(ROWS_WE_MAY_SPEND_A_DAY < ROWS_A_DAY) };
        assert!(!out_of_budget(&spent(ROWS_WE_MAY_SPEND_A_DAY - 1, "2026-09-14"), at("2026-09-14T00:00:00Z")));
        assert!(out_of_budget(&spent(ROWS_WE_MAY_SPEND_A_DAY, "2026-09-14"), at("2026-09-14T00:00:00Z")));
    }

    /// A write fits where what today has spent and what it will cost stay within the line, and a count
    /// carrying another day's date leaves the whole of the line to fit in.
    #[test]
    fn a_write_fits_what_is_left_of_the_day() {
        let now = at("2026-09-14T10:00:00Z");
        let left = spent(ROWS_WE_MAY_SPEND_A_DAY - 4_000, "2026-09-14");
        assert!(fits_today(&left, 4_000, now));
        assert!(!fits_today(&left, 4_001, now));
        assert!(fits_today(&left, ROWS_WE_MAY_SPEND_A_DAY, at("2026-09-15T00:00:01Z")), "midnight UTC lifts it");
        assert!(!fits_today(&Carried::default(), ROWS_WE_MAY_SPEND_A_DAY + 1, now), "no day holds more than the line");
    }

    /// A quiet that was asked for holds until the moment it named, and no longer.
    #[test]
    fn a_quiet_holds_until_the_moment_it_named() {
        let left = be_quiet_for(&Carried::default(), Duration::from_secs(60), at("2026-09-14T10:00:00Z"));
        assert_eq!(quiet(&left, at("2026-09-14T10:00:30Z")), Some(Duration::from_secs(30)));
        assert_eq!(quiet(&left, at("2026-09-14T10:01:00Z")), None);
        assert_eq!(quiet(&left, at("2026-09-14T11:00:00Z")), None);
    }

    /// A wait longer than an hour is held to an hour. The server names the wait and it is honoured, but a
    /// number nothing here produced must not be able to wedge the sending for a week.
    #[test]
    fn a_wait_nothing_here_produced_cannot_wedge_the_sending() {
        let now = at("2026-09-14T10:00:00Z");
        let left = be_quiet_for(&Carried::default(), Duration::from_secs(60 * 60 * 24 * 7), now);
        assert_eq!(quiet(&left, now), Some(LONGEST_QUIET));
    }

    /// A wait of nothing writes no mark: there is nothing to wait for, and a mark would only be read back
    /// as already past.
    #[test]
    fn a_wait_of_nothing_writes_no_mark() {
        let left = be_quiet_for(&Carried::default(), Duration::ZERO, at("2026-09-14T10:00:00Z"));
        assert_eq!(left.quiet_until, None);
    }

    /// A mark this build cannot read is no mark: the sending goes ahead, and the server says so again if
    /// it meant it.
    #[test]
    fn a_mark_that_cannot_be_read_is_no_mark() {
        let left = Carried { quiet_until: Some("soon".into()), ..Carried::default() };
        assert_eq!(quiet(&left, at("2026-09-14T10:00:00Z")), None);
    }

    /// `Retry-After` arrives as seconds and as a date, and both are read. A build that read only the
    /// first put the date itself into a sentence about seconds.
    #[test]
    fn a_retry_after_is_read_whichever_way_it_is_written() {
        let now = at("2026-08-30T05:00:00Z");
        assert_eq!(the_wait_asked("60", now), Some(Duration::from_secs(60)));
        assert_eq!(the_wait_asked("  60  ", now), Some(Duration::from_secs(60)));
        assert_eq!(
            the_wait_asked("Wed, 30 Aug 2026 06:00:00 GMT", now),
            Some(Duration::from_secs(60 * 60))
        );
        assert_eq!(the_wait_asked("", now), None);
        assert_eq!(the_wait_asked("soon", now), None);
    }

    /// The day name in front of a date is dropped rather than judged. It says nothing the date does not,
    /// and a server that writes the wrong one has still named the moment — 30 August 2026 was a Sunday.
    #[test]
    fn the_day_name_in_front_of_a_date_is_not_judged() {
        let now = at("2026-08-30T05:00:00Z");
        assert_eq!(
            the_wait_asked("Sun, 30 Aug 2026 06:00:00 GMT", now),
            the_wait_asked("Wed, 30 Aug 2026 06:00:00 GMT", now)
        );
    }

    /// A date already past, and a number that is not positive, are both a wait of nothing — which is
    /// still a wait that was asked for. The caller learns the answer named one and waits no time at all.
    #[test]
    fn a_wait_already_over_is_still_a_wait_that_was_asked_for() {
        let now = at("2026-08-30T07:00:00Z");
        assert_eq!(the_wait_asked("Wed, 30 Aug 2026 06:00:00 GMT", now), Some(Duration::ZERO));
        assert_eq!(the_wait_asked("0", now), Some(Duration::ZERO));
        assert_eq!(the_wait_asked("-5", now), Some(Duration::ZERO));
    }

    /// A wait reads as a person says one, not as nine digits in the middle of a sentence.
    #[test]
    fn a_wait_reads_the_way_a_person_says_one() {
        assert_eq!(the_wait_in_words(Duration::from_millis(45_400)), "45s");
        assert_eq!(the_wait_in_words(Duration::from_secs(60)), "1m");
        assert_eq!(the_wait_in_words(Duration::from_secs(90)), "1m30s");
    }
}
