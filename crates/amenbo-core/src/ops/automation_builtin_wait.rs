//! **The built-in that waits** — until the time it is handed, or for the time it is set to, and then on
//! by [`DONE_EXIT`] (`AMB-D-983`, `AMB-D-1234`).
//!
//! **Its step is under way for as long as it waits** ([`Work::Holds`]). Opening it writes the execution
//! and carries nothing out, so the run stands on a running step, as it does while an agent works one.
//! When the wait ends is read off that execution — the time handed to its input ([`TIME`]), or else the
//! moment it was opened plus the time the settings add up to ([`super::automation_builtin::held_until`])
//! — rather than kept anywhere of its own: all of them are written once and never change, so no timer or
//! thread is started for it either.
//!
//! **The input comes first.** A step that fails hands on the time its limit lifts through the error way
//! out, and a wire takes it here, so a run can wait until then and go back. Where nothing was handed,
//! the settings say how long. A time already past ends the wait on the next look; one more than 366
//! days after the step was opened, or one written without its offset from UTC, is refused, and the step
//! leaves by the error way out.
//!
//! **The first version takes no input** and waits as it always did: the moment it was opened, plus the
//! settings. A run whose step was read from it keeps that (`AMB-D-1000`, `AMB-D-1219`).
//!
//! **What ends it is the thread that keeps runs going**, which reads when its time comes once the step
//! is opened ([`super::automation_builtin::standing`]), compares it with the clock on the look it
//! already takes at a run with a step under way, and reports the step done
//! ([`super::automation_builtin::time_up`]), which asks again whether it is due
//! ([`super::automation_builtin::due`]). From that report on it is the road
//! an agent's report takes: a pause asked for while it waited takes hold as it ends, and a stop ends it
//! at once. **Closing the app does not end it**: the next start's sweep, which stops every other run
//! caught `running`, leaves a run waiting here as it is ([`super::automation_stop::sweep`]), and the
//! first look after it ends the wait where its time has passed meanwhile.
//!
//! **Not the waiting the built-in that takes a task does** ([`super::automation_builtin::waiting`]).
//! A step that waits there has not been opened, so a pause takes hold at once — this one would pause
//! unlike any other step.

use chrono::{DateTime, Duration};

use crate::error::{Error, ErrorCode, Msg, Result};
use crate::model::{AutomationCfgKind, AutomationPortKind, RunDefCfg, DONE_EXIT};
use crate::ops::automation_builtin::{
    answer, Builtin, BuiltinExit, BuiltinPort, BuiltinSetting, Hold, NeedsTask, Until, Work,
};
use crate::time::Timestamp;

/// The settings that add up to how long it waits. Each left unanswered counts as none.
pub const HOURS: &str = "時間";
pub const MINUTES: &str = "分";
pub const SECONDS: &str = "秒";

/// **The input that names the time to wait until** — Unix seconds, or RFC 3339 with its offset. Left
/// empty, the settings say how long.
pub const TIME: &str = "時刻";

/// The furthest it waits, from the moment its step was opened: a year of seconds is far past any wait a
/// run is left for, and keeps the sum from overflowing.
const FURTHEST: i64 = 366 * 24 * 3600;

/// **What the first version said it does** — the words its library action was written with, which stay
/// in the store for the placements still on it, so the dictionary keeps them beside this version's.
#[cfg(test)]
pub(super) const DOES_V1: &str = "設定した時間だけ待ってから、「完了」から出る";

pub(super) const WAIT: Builtin = Builtin {
    key: "wait",
    version: 2,
    name: "待つ",
    does: "「時刻」の入力があればその時刻まで、空なら設定した時間だけ待ってから、「完了」から出る",
    steps: &[
        "設定の時間・分・秒を足した長さだけ、ステップを開いたまま待つ",
        "「時刻」の入力があれば、設定の長さではなくその時刻まで待つ。受ける形は Unix 秒と、オフセット付きの RFC 3339。過去の時刻ならすぐに待ち終わる",
        "時間が来たら「完了」から出る。待っているあいだの一時停止は待ち終わってから効き、停止はすぐに効く",
    ],
    halts: &[
        "設定の時間・分・秒のどれかが、0 以上の整数ではない",
        "「時刻」の入力が、Unix 秒でもオフセット付きの RFC 3339 でもない",
        "「時刻」の入力が、ステップを開いてから 366 日より先",
    ],
    settings: &[
        BuiltinSetting { name: HOURS, kind: AutomationCfgKind::Number, required: false, options: None },
        BuiltinSetting { name: MINUTES, kind: AutomationCfgKind::Number, required: false, options: None },
        BuiltinSetting { name: SECONDS, kind: AutomationCfgKind::Number, required: false, options: None },
    ],
    ins: &[BuiltinPort { name: TIME, kind: AutomationPortKind::Value, required: false }],
    exits: &[BuiltinExit { name: DONE_EXIT, outs: &[] }],
    chooses: None,
    needs_task: NeedsTask::No,
    work: Work::Holds(until),
};

/// **When the wait ends** — at the time handed to [`TIME`] where something was and this version takes
/// it, and otherwise once the settings' length has passed since the step was opened.
fn until(hold: &Hold<'_>) -> Result<Until> {
    let handed = match hold.version {
        1 => None,
        _ => hold.input(TIME).map(|value| time_of(value, hold.opened)).transpose()?.flatten(),
    };
    if let Some(at) = handed {
        return Ok(Until { at, set_for: None });
    }
    let set_for = how_long(hold.cfg)?;
    Ok(Until { at: Timestamp(hold.opened.0 + set_for), set_for: Some(set_for) })
}

/// **How long it waits**, from the three settings. An answer that is not a whole number of zero or more
/// is refused, and the step leaves by the error way out rather than wait for a time nobody set.
fn how_long(cfg: &[RunDefCfg]) -> Result<Duration> {
    let mut total = Duration::zero();
    for (name, per) in [(HOURS, 3600), (MINUTES, 60), (SECONDS, 1)] {
        let n = count(name, answer(cfg, name))?;
        total += Duration::seconds(n * per);
    }
    Ok(total)
}

/// One setting's answer as a whole number — JSON, a number or the digits of one in a string.
fn count(name: &str, value: Option<&str>) -> Result<i64> {
    let Some(value) = value else { return Ok(0) };
    let read = match serde_json::from_str::<serde_json::Value>(value) {
        Ok(serde_json::Value::Null) => return Ok(0),
        Ok(serde_json::Value::Number(n)) => n.as_i64(),
        Ok(serde_json::Value::String(s)) if s.trim().is_empty() => return Ok(0),
        Ok(serde_json::Value::String(s)) => s.trim().parse::<i64>().ok(),
        _ => None,
    };
    match read {
        Some(n) if (0..=FURTHEST).contains(&n) => Ok(n),
        _ => Err(Error::Invalid(
            Msg::new(format!(
                "the setting '{name}' says how long to wait, and {value} is not a whole number of zero or more"
            ))
            .coded(ErrorCode::InvalidWaitNotACount)
            .with("value", value),
        )),
    }
}

/// **The time handed to [`TIME`]**, or `None` where nothing was — empty, or `null`. Unix seconds are a
/// whole number, bare or quoted; anything else is read as RFC 3339, which does not read a time written
/// without its offset. One that cannot be read, or that lies more than 366 days after `opened`, is
/// refused. A time already past is not: the wait ends on the next look.
fn time_of(value: &str, opened: Timestamp) -> Result<Option<Timestamp>> {
    let written = value.trim();
    let text = match serde_json::from_str::<serde_json::Value>(written) {
        Ok(serde_json::Value::Null) => return Ok(None),
        Ok(serde_json::Value::String(s)) => s.trim().to_string(),
        _ => written.to_string(),
    };
    if text.is_empty() {
        return Ok(None);
    }
    let digits = text.strip_prefix('-').unwrap_or(&text);
    let read = match !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        true => match text.parse::<i64>().ok().and_then(|n| DateTime::from_timestamp(n, 0)) {
            Some(at) => Some(Timestamp(at)),
            // Digits too many for any date are further off than a year.
            None => return Err(too_far(value)),
        },
        false => Timestamp::parse_rfc3339(&text),
    };
    let Some(at) = read else {
        return Err(Error::Invalid(
            Msg::new(format!(
                "the input '{TIME}' names the time to wait until, and {value} is neither Unix seconds nor RFC 3339 with an offset"
            ))
            .coded(ErrorCode::InvalidWaitNotATime)
            .with("value", value),
        ));
    };
    if at.0 - opened.0 > Duration::seconds(FURTHEST) {
        return Err(too_far(value));
    }
    Ok(Some(at))
}

/// The refusal of a time more than 366 days after the step was opened.
fn too_far(value: &str) -> Error {
    Error::Invalid(
        Msg::new(format!(
            "the input '{TIME}' names the time to wait until, and {value} is more than 366 days after the step was opened"
        ))
        .coded(ErrorCode::InvalidWaitTooFar)
        .with("value", value),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        ActorKind, Automation, AutomationPictureOwner, AutomationPortDirection, AutomationRun,
        AutomationRunStatus, AutomationRunStep, AutomationRunStepStatus, AutomationRunValue, RunDefExit,
        RunDefIn, ERROR_EXIT,
    };
    use crate::ops::automation::{self, EdgeTarget, NewAutomation};
    use crate::ops::automation_builtin::{action, due, held_until, hold, time_up, time_up_at, write_action, Held};
    use crate::ops::automation_builtin_take::TAKEN;
    use crate::ops::automation_report::Next;
    use crate::ops::automation_run::{launch_past_the_task_checks as launch, nothing_asked, Launcher};
    use crate::ops::automation_step::Opened;
    use crate::ops::test_support::open;
    use crate::ops::test_support::{give_to, mk_project, mk_task_in, start_at, with_tx};
    use crate::store_engine::{read, record, WriteTx};

    fn cfg(answers: &[(&str, &str)]) -> Vec<RunDefCfg> {
        answers
            .iter()
            .map(|(name, value)| RunDefCfg {
                name: name.to_string(),
                kind: AutomationCfgKind::Number,
                required: false,
                options: None,
                value: Some(value.to_string()),
            })
            .collect()
    }

    /// **The three settings add up, and what is left unanswered counts as none.** A number written as a
    /// string is read the same; anything else is refused.
    #[test]
    fn how_long_adds_the_settings_up() {
        assert_eq!(how_long(&[]).expect("none"), Duration::zero());
        let set = cfg(&[(HOURS, "1"), (MINUTES, "\"2\""), (SECONDS, "3")]);
        assert_eq!(how_long(&set).expect("set"), Duration::seconds(3723));
        for wrong in ["-1", "1.5", "\"soon\"", "[1]"] {
            assert!(how_long(&cfg(&[(SECONDS, wrong)])).is_err(), "{wrong} is refused");
        }
    }

    /// Take a task, wait, and close it — the round ends on the done way out of the close, and the run
    /// where there was nothing to take. Answers the automation, the wait and the role whose round starts
    /// at the take.
    fn picture(tx: &WriteTx<'_>, project: i64) -> (Automation, i64, i64) {
        let wait = action(tx, "wait").expect("the built-in").id;
        picture_waiting_on(tx, project, wait)
    }

    /// [`picture`], with the wait placed from this library action.
    fn picture_waiting_on(tx: &WriteTx<'_>, project: i64, wait_action: i64) -> (Automation, i64, i64) {
        let automation =
            automation::add(tx, project, NewAutomation { name: "wait".into(), failures_to: Some(crate::model::FailuresTo::Human), ..Default::default() })
                .expect("automation");
        let on = AutomationPictureOwner::Automation;
        let place = |key: &str| {
            automation::placement_add(tx, automation.id, action(tx, key).expect("the built-in").id).expect("place")
        };
        let take = place("take_task");
        let wait = automation::placement_add(tx, automation.id, wait_action).expect("place");
        let close = place("close_task");
        automation::edge_add(tx, on, take.id, Some(TAKEN), EdgeTarget::Go(wait.id), None).expect("on");
        automation::edge_add(tx, on, wait.id, None, EdgeTarget::Go(close.id), None).expect("on");
        automation::edge_add(tx, on, close.id, None, EdgeTarget::Done, None).expect("closes");
        let role = start_at(tx, automation.id, take.id);
        (automation, wait.id, role)
    }

    fn launched(tx: &WriteTx<'_>, automation: &Automation) -> AutomationRun {
        let by = Launcher { default_agent: None, startable: None, models: nothing_asked(), workspace_open: Some(true), by: Some(ActorKind::Ai) };
        launch(tx, automation.id, &by).expect("launch")
    }

    /// Open the entry, which takes the task, and open the wait after it — answering its seconds first.
    fn opened_wait(tx: &WriteTx<'_>, seconds: &str) -> (AutomationRun, i64) {
        let project = mk_project(tx, "amenbo");
        let wait = action(tx, "wait").expect("the built-in").id;
        opened_wait_on(tx, project, wait, seconds)
    }

    /// [`opened_wait`], on a wait placed from this library action.
    fn opened_wait_on(tx: &WriteTx<'_>, project: i64, wait_action: i64, seconds: &str) -> (AutomationRun, i64) {
        let task = mk_task_in(tx, "one", Some(project));
        crate::ops::task::set_assignee(tx, task, Some(ActorKind::Ai), ActorKind::Ai).expect("the AI's");
        let (automation, wait, role) = picture_waiting_on(tx, project, wait_action);
        give_to(tx, task, role);
        automation::cfg_set(tx, wait, SECONDS, Some(seconds)).expect("answer");
        let run = launched(tx, &automation);
        let entry = crate::ops::automation_run::current_defs(tx.conn(), run.id)
            .expect("defs")
            .into_iter()
            .find(|d| d.builtin.as_deref() == Some("take_task"))
            .expect("the entry");
        let Opened::Carried { next: Next::Step(wait_def), .. } = open(tx, run.id, entry.key(), None).expect("take")
        else {
            panic!("the take goes on to the wait");
        };
        let Opened::Holding { run_step_id } = open(tx, run.id, wait_def.key(), None).expect("wait") else {
            panic!("the wait holds its step open");
        };
        (run, run_step_id)
    }

    /// **Opening it carries nothing out**: its step stands under way, and the run is running on it —
    /// until the time the settings say has passed since it was opened, when it is due and reports done.
    /// The watch does not take it for a script step nobody waits for (`AMB-D-1237`).
    #[test]
    fn a_wait_holds_its_step_until_its_time_comes() {
        with_tx(|tx| {
            let (run, run_step_id) = opened_wait(tx, "90");
            let step = read::automation_run_step(tx.conn(), run_step_id).expect("read").expect("row");
            assert_eq!(step.status, AutomationRunStepStatus::Running);
            assert_eq!(step.exit_id, None, "nothing reported yet");
            // Under way with nothing running it is its right shape, and not a script's left behind.
            let standing = crate::ops::automation_builtin::standing(tx.conn(), &step).expect("read");
            assert!(!standing.script);
            let until = held_until(tx.conn(), &step).expect("until").expect("a wait holds");
            let started = step.started_at.expect("started");
            assert_eq!(until.0 - started.0, Duration::seconds(90));

            assert_eq!(due(tx.conn(), run.id, started).expect("due"), None, "not yet");
            assert!(time_up(tx, run_step_id).is_err(), "and ending it now is refused");
            let later = Timestamp(until.0 + Duration::seconds(1));
            assert_eq!(due(tx.conn(), run.id, later).expect("due"), Some(run_step_id));

            // Ended as if its time had come: the run walks on from the done way out as after an agent's report.
            let Next::Step(close) = time_up_at(tx, run_step_id, later).expect("end") else {
                panic!("the done way out goes on to the close");
            };
            let step = read::automation_run_step(tx.conn(), run_step_id).expect("read").expect("row");
            assert_eq!(step.report, format!("waited 0h 1m 30s, until {}", until.to_rfc3339_z()));
            assert_eq!(step.exit_id, crate::ops::test_support::way_out(tx, run_step_id, DONE_EXIT));
            // The close ends the round, and the run goes round to its entry, which finds nothing left.
            let Opened::Carried { next: Next::Step(again), .. } = open(tx, run.id, close.key(), None).expect("close")
            else {
                panic!("the round is over, and the run goes round to its entry");
            };
            assert!(matches!(open(tx, run.id, again.key(), None).expect("take again"), Opened::LeftToWait { .. }));
            let run = read::automation_run(tx.conn(), run.id).expect("read").expect("run");
            assert_eq!(run.status, AutomationRunStatus::Completed);
        });
    }

    /// **A wait whose time has come reports done**, and a pause asked for while it waited takes hold
    /// then, as it does when an agent's step reports.
    #[test]
    fn a_pause_takes_hold_when_the_wait_ends() {
        with_tx(|tx| {
            let (run, run_step_id) = opened_wait(tx, "0");
            crate::ops::automation_stop::pause(tx, run.id).expect("pause");
            let still = read::automation_run(tx.conn(), run.id).expect("read").expect("run");
            assert_eq!(still.status, AutomationRunStatus::Running, "the wait is under way, so the pause waits for it");
            assert_eq!(due(tx.conn(), run.id, Timestamp::now()).expect("due"), Some(run_step_id));
            let ended = time_up(tx, run_step_id).expect("time up");
            assert!(matches!(ended, Next::Paused(_)), "the pause takes hold now: {ended:?}");
        });
    }

    /// **A stop ends the wait at once**, as it ends an agent's step: nothing is left under way, and
    /// nothing is due.
    #[test]
    fn a_stop_ends_the_wait() {
        with_tx(|tx| {
            let (run, run_step_id) = opened_wait(tx, "3600");
            crate::ops::automation_stop::stop(tx, run.id, crate::ops::automation_stop::Ending::Canceled).expect("stop");
            let far = Timestamp(Timestamp::now().0 + Duration::days(1));
            assert_eq!(due(tx.conn(), run.id, far).expect("due"), None);
            assert!(time_up(tx, run_step_id).is_err());
        });
    }

    fn at(text: &str) -> Timestamp {
        Timestamp::parse_rfc3339(text).expect("a time")
    }

    /// Read when the wait ends, as a step of this version opened at `opened` would.
    fn until_of(version: i64, cfg: &[RunDefCfg], time: Option<&str>, opened: Timestamp) -> Result<Until> {
        let ins: Vec<(String, Option<String>)> = vec![(TIME.to_string(), time.map(str::to_string))];
        until(&Hold { cfg, ins: &ins, opened, version })
    }

    fn code_of(refused: Result<Until>) -> Option<ErrorCode> {
        match refused {
            Err(Error::Invalid(msg)) => msg.code(),
            other => panic!("refused as invalid, not {other:?}"),
        }
    }

    /// **The time handed in comes before the settings**, in either form it takes, and the settings say
    /// how long only where nothing was handed. A time already past is taken as it is.
    #[test]
    fn the_time_handed_in_comes_before_the_settings() {
        let opened = at("2026-12-01T00:00:00Z");
        let set = cfg(&[(SECONDS, "90")]);
        let handed = |time: &str| until_of(2, &set, Some(time), opened).expect(time);
        let nine = Until { at: at("2026-12-01T09:00:00Z"), set_for: None };
        assert_eq!(handed("2026-12-01T18:00:00+09:00"), nine);
        assert_eq!(handed("2026-12-01T09:00:00Z"), nine);
        let unix = nine.at.0.timestamp().to_string();
        assert_eq!(handed(&unix), nine);
        assert_eq!(handed(&format!("\"{unix}\"")), nine, "quoted");
        assert_eq!(handed(&format!(" {unix}\n")), nine, "with blanks around it");
        let past = Until { at: at("2020-01-01T00:00:00Z"), set_for: None };
        assert_eq!(handed("2020-01-01T00:00:00Z"), past, "a time past is not refused");

        let after_the_settings =
            Until { at: Timestamp(opened.0 + Duration::seconds(90)), set_for: Some(Duration::seconds(90)) };
        for empty in [None, Some(""), Some("  "), Some("null"), Some("\"\"")] {
            assert_eq!(until_of(2, &set, empty, opened).expect("empty"), after_the_settings, "{empty:?}");
        }
        // A wait of exactly 366 days is taken; a second past it is not.
        let furthest = Timestamp(opened.0 + Duration::days(366));
        assert_eq!(handed(&furthest.to_rfc3339_z()).at, furthest);
    }

    /// **A time it cannot wait on is refused**, saying which: one without its offset or not a time at
    /// all, and one more than 366 days after the step was opened.
    #[test]
    fn a_time_it_cannot_wait_on_is_refused() {
        let opened = at("2026-12-01T00:00:00Z");
        for wrong in ["2026-12-01T09:00:00", "2026-12-01", "soon", "1.5", "[1]", "-"] {
            let code = code_of(until_of(2, &[], Some(wrong), opened));
            assert_eq!(code, Some(ErrorCode::InvalidWaitNotATime), "{wrong}");
        }
        let too_far = Timestamp(opened.0 + Duration::days(366) + Duration::seconds(1));
        for wrong in [too_far.to_rfc3339_z(), too_far.0.timestamp().to_string(), "99999999999999999999".to_string()] {
            let code = code_of(until_of(2, &[], Some(&wrong), opened));
            assert_eq!(code, Some(ErrorCode::InvalidWaitTooFar), "{wrong}");
        }
    }

    /// **The first version takes no input**: a step read from it waits for its settings, whatever it is
    /// handed.
    #[test]
    fn the_first_version_waits_for_its_settings() {
        let opened = at("2026-12-01T00:00:00Z");
        let set = cfg(&[(MINUTES, "1")]);
        let until = until_of(1, &set, Some("2026-12-02T00:00:00Z"), opened).expect("v1");
        let a_minute = Duration::minutes(1);
        assert_eq!(until, Until { at: Timestamp(opened.0 + a_minute), set_for: Some(a_minute) });
    }

    /// Write down that `value` was handed to the time input of this opened wait — as the opening does
    /// for a value a wire brought.
    fn hand_time(tx: &WriteTx<'_>, run_step_id: i64, value: &str) -> AutomationRunStep {
        let step = read::automation_run_step(tx.conn(), run_step_id).expect("read").expect("row");
        let def = crate::ops::automation_run::def_of(tx.conn(), &step).expect("def").expect("the wait");
        let ins: Vec<RunDefIn> = serde_json::from_str(&def.ins).expect("ins");
        let port = ins.iter().find(|i| i.port.name == TIME).expect("the time input").port.clone();
        let now = Timestamp::now();
        let handed = AutomationRunValue {
            id: read::next_id(tx.conn(), "automation_run_value").expect("id"),
            run_step_id,
            direction: AutomationPortDirection::In,
            exit_id: None,
            port_id: port.id,
            kind: port.kind,
            value: Some(value.to_string()),
            attachment_id: None,
            task_id: None,
            from_run_step_id: None,
            created_at: now,
            updated_at: now,
        };
        crate::ops::emit_create(tx, record::automation_run_value(&handed)).expect("hand");
        step
    }

    /// **A time handed in is waited until**, over the settings, and said in the report.
    #[test]
    fn a_time_handed_in_is_waited_until() {
        with_tx(|tx| {
            let (run, run_step_id) = opened_wait(tx, "90");
            let step = read::automation_run_step(tx.conn(), run_step_id).expect("read").expect("row");
            let started = step.started_at.expect("started");
            let when = Timestamp(started.0 + Duration::hours(2));
            let step = hand_time(tx, run_step_id, &when.to_rfc3339_z());
            assert_eq!(held_until(tx.conn(), &step).expect("until"), Some(when), "the input, not the 90 seconds");
            let after_the_settings = Timestamp(started.0 + Duration::seconds(91));
            assert_eq!(due(tx.conn(), run.id, after_the_settings).expect("due"), None, "the settings are not waited for");
            assert_eq!(due(tx.conn(), run.id, when).expect("due"), Some(run_step_id));
            time_up_at(tx, run_step_id, when).expect("end");
            let step = read::automation_run_step(tx.conn(), run_step_id).expect("read").expect("row");
            assert_eq!(step.report, format!("waited until {}", when.to_rfc3339_z()));
            assert_eq!(step.exit_id, crate::ops::test_support::way_out(tx, run_step_id, DONE_EXIT));
        });
    }

    /// **A time already past ends the wait on the next look**, and a pause asked for meanwhile takes
    /// hold then, as it does after a wait for the settings.
    #[test]
    fn a_time_past_ends_the_wait_and_a_pause_takes_hold_then() {
        with_tx(|tx| {
            let (run, run_step_id) = opened_wait(tx, "3600");
            hand_time(tx, run_step_id, "2020-01-01T00:00:00Z");
            crate::ops::automation_stop::pause(tx, run.id).expect("pause");
            let still = read::automation_run(tx.conn(), run.id).expect("read").expect("run");
            assert_eq!(still.status, AutomationRunStatus::Running, "the wait is under way, so the pause waits for it");
            assert_eq!(due(tx.conn(), run.id, Timestamp::now()).expect("due"), Some(run_step_id));
            let ended = time_up(tx, run_step_id).expect("time up");
            assert!(matches!(ended, Next::Paused(_)), "the pause takes hold now: {ended:?}");
        });
    }

    /// **A time it cannot wait on leaves by the error way out** as the step is held, saying why.
    #[test]
    fn a_time_it_cannot_wait_on_leaves_by_the_error_way_out() {
        with_tx(|tx| {
            let (_, run_step_id) = opened_wait(tx, "90");
            let step = hand_time(tx, run_step_id, "2026-12-01T09:00:00");
            let def = crate::ops::automation_run::def_of(tx.conn(), &step).expect("def").expect("the wait");
            let exits: Vec<RunDefExit> = serde_json::from_str(&def.exits).expect("exits");
            let Some(Held::FellOver(next)) = hold(tx, &step, &def, &exits).expect("hold") else {
                panic!("a time without its offset is not waited on");
            };
            assert!(matches!(*next, Next::Halted(_)), "the error way out halts: {next:?}");
            let step = read::automation_run_step(tx.conn(), run_step_id).expect("read").expect("row");
            assert!(step.report.contains("2026-12-01T09:00:00"), "{}", step.report);
            assert_eq!(step.exit_id, crate::ops::test_support::way_out(tx, run_step_id, ERROR_EXIT));
        });
    }

    /// **A run whose wait was placed from the first version waits as it did**: for its settings, with
    /// the report it always left.
    #[test]
    fn a_wait_of_the_first_version_waits_as_it_did() {
        const WAIT_V1: Builtin = Builtin { version: 1, ins: &[], ..WAIT };
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let v1 = write_action(tx, &WAIT_V1, None, None).expect("the first version's action");
            assert_eq!(v1.builtin_version, Some(1));
            let (run, run_step_id) = opened_wait_on(tx, project, v1.id, "90");
            let step = read::automation_run_step(tx.conn(), run_step_id).expect("read").expect("row");
            let started = step.started_at.expect("started");
            let until = held_until(tx.conn(), &step).expect("until").expect("a wait holds");
            assert_eq!(until, Timestamp(started.0 + Duration::seconds(90)));
            assert_eq!(due(tx.conn(), run.id, until).expect("due"), Some(run_step_id));
            time_up_at(tx, run_step_id, until).expect("end");
            let step = read::automation_run_step(tx.conn(), run_step_id).expect("read").expect("row");
            assert_eq!(step.report, "waited 0h 1m 30s");
        });
    }

    /// **A setting nobody could wait on is not waited on.** It is refused as it is answered; one that got
    /// onto a run all the same — written before that was checked — leaves by the error way out as the
    /// step is opened, saying why.
    #[test]
    fn a_wait_set_wrong_is_refused_and_leaves_by_the_error_way_out() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let task = mk_task_in(tx, "one", Some(project));
            crate::ops::task::set_assignee(tx, task, Some(ActorKind::Ai), ActorKind::Ai).expect("the AI's");
            let (automation, wait, role) = picture(tx, project);
            give_to(tx, task, role);
            for wrong in ["\"soon\"", "-5", "1.5"] {
                let refused = automation::cfg_set(tx, wait, SECONDS, Some(wrong));
                assert!(refused.is_err(), "{wrong} is not a number of seconds to wait");
            }
            automation::cfg_set(tx, wait, SECONDS, Some("90")).expect("an answer that passes");
            let run = launched(tx, &automation);
            let entry = crate::ops::automation_run::current_defs(tx.conn(), run.id)
                .expect("defs")
                .into_iter()
                .find(|d| d.builtin.as_deref() == Some("take_task"))
                .expect("the entry");
            let Opened::Carried { next: Next::Step(wait_def), .. } = open(tx, run.id, entry.key(), None).expect("take")
            else {
                panic!("the take goes on to the wait");
            };
            // The saved version the run reads is written on past the checks, as only a store carried in
            // from elsewhere could be.
            let written = tx
                .conn()
                .execute(
                    r#"UPDATE automation_version SET cfgs = REPLACE(cfgs, '"value":"90"', '"value":"\"soon\""')
                        WHERE automation_id = ?1 AND version = ?2"#,
                    rusqlite::params![automation.id, run.automation_version],
                )
                .expect("an answer past the checks");
            assert_eq!(written, 1, "the version holds the answer");
            let Opened::Carried { run_step_id, next } = open(tx, run.id, wait_def.key(), None).expect("wait") else {
                panic!("a wait set wrong is not held");
            };
            assert!(matches!(next, Next::Halted(_)), "the error way out halts: {next:?}");
            let step = read::automation_run_step(tx.conn(), run_step_id).expect("read").expect("row");
            assert!(step.report.contains("soon"), "{}", step.report);
        });
    }

    /// The task a run's current stretch holds.
    fn task_of(tx: &WriteTx<'_>, run: i64) -> i64 {
        read::automation_run_task_last(tx.conn(), run).expect("read").and_then(|s| s.task_id).expect("a task")
    }

    /// **A restart leaves a run waiting here as it is, and stops the rest.** The run stays running on
    /// its held step with its task in hand, and is not among the runs the sweep answers; a run that was
    /// standing before a step of its own fails as a crash, as it did.
    #[test]
    fn a_restart_leaves_a_waiting_run_waiting() {
        with_tx(|tx| {
            let (waiting, run_step_id) = opened_wait(tx, "3600");
            let task = task_of(tx, waiting.id);
            let status_before = read::task_status(tx.conn(), task).expect("read");

            let project = read::automation_run(tx.conn(), waiting.id).expect("read").expect("run").project_id;
            let (automation, _, role) = picture(tx, project);
            let another = mk_task_in(tx, "two", Some(project));
            crate::ops::task::set_assignee(tx, another, Some(ActorKind::Ai), ActorKind::Ai).expect("the AI's");
            give_to(tx, another, role);
            let other = launched(tx, &automation);
            assert_eq!(other.status, AutomationRunStatus::Running);

            assert_eq!(crate::ops::automation_stop::stranded(tx.conn()).expect("stranded"), vec![other.id]);
            let stopped = crate::ops::automation_stop::sweep(tx).expect("sweep");
            assert_eq!(stopped.iter().map(|r| r.id).collect::<Vec<_>>(), vec![other.id]);
            let other = read::automation_run(tx.conn(), other.id).expect("read").expect("run");
            assert_eq!(other.status, AutomationRunStatus::Failed, "a run standing elsewhere is stopped");

            let run = read::automation_run(tx.conn(), waiting.id).expect("read").expect("run");
            assert_eq!(run.status, AutomationRunStatus::Running, "the waiting run goes on");
            let step = read::automation_run_step(tx.conn(), run_step_id).expect("read").expect("row");
            assert_eq!(step.status, AutomationRunStepStatus::Running, "still held");
            assert_eq!(task_of(tx, waiting.id), task, "the task stays in hand");
            assert_eq!(read::task_status(tx.conn(), task).expect("read"), status_before, "and is not handed back");
        });
    }

    /// **The first look after a restart ends the wait where its time passed while the app was closed.**
    /// The clock is handed in: before the time, nothing is due; after it, the step reports done and the
    /// run goes on to the close.
    #[test]
    fn the_first_look_after_a_restart_ends_a_wait_whose_time_has_passed() {
        with_tx(|tx| {
            let (run, run_step_id) = opened_wait(tx, "7200");
            let step = read::automation_run_step(tx.conn(), run_step_id).expect("read").expect("row");
            let until = held_until(tx.conn(), &step).expect("until").expect("a wait holds");
            assert!(crate::ops::automation_stop::sweep(tx).expect("sweep").is_empty());

            let before = Timestamp(until.0 - Duration::seconds(1));
            assert_eq!(due(tx.conn(), run.id, before).expect("due"), None, "not yet");
            let hours_later = Timestamp(until.0 + Duration::hours(5));
            assert_eq!(due(tx.conn(), run.id, hours_later).expect("due"), Some(run_step_id));
            let Next::Step(close) = time_up_at(tx, run_step_id, hours_later).expect("end") else {
                panic!("the done way out goes on to the close");
            };
            assert_eq!(close.builtin.as_deref(), Some("close_task"));
            let step = read::automation_run_step(tx.conn(), run_step_id).expect("read").expect("row");
            assert_eq!(step.exit_id, crate::ops::test_support::way_out(tx, run_step_id, DONE_EXIT));
        });
    }

    /// **A wait placed from the first version goes on waiting through a restart too** — when it ends is
    /// read off the step whatever the version (`AMB-D-1219`).
    #[test]
    fn a_restart_leaves_a_wait_of_the_first_version_waiting() {
        const WAIT_V1: Builtin = Builtin { version: 1, ins: &[], ..WAIT };
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let v1 = write_action(tx, &WAIT_V1, None, None).expect("the first version's action");
            let (run, run_step_id) = opened_wait_on(tx, project, v1.id, "90");
            assert!(crate::ops::automation_stop::sweep(tx).expect("sweep").is_empty());
            let run = read::automation_run(tx.conn(), run.id).expect("read").expect("run");
            assert_eq!(run.status, AutomationRunStatus::Running);
            let step = read::automation_run_step(tx.conn(), run_step_id).expect("read").expect("row");
            assert_eq!(step.status, AutomationRunStepStatus::Running);
        });
    }
}
