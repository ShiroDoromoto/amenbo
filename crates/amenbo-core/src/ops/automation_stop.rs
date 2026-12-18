//! **Stopping a run** — pausing it, picking it up again, ending it, and the one cleanup every one of
//! those goes through.
//!
//! **A run ends by exactly one road** ([`ended`]), and says which of three endings it was
//! ([`Ending`], `AMB-D-955`): completed, failed or canceled. Every ending but completed owes the same
//! two acts: release the task the run was holding, and leave a line on that task saying what became of
//! it — unless the task is closed by then, which takes no line. A road per ending would have been a place per ending for one of the two to be forgotten.
//!
//! **Pausing is a request, not a stop.** An action under way is not cut in half — its step is an agent
//! in a terminal, mid-sentence, or a built-in half way through its git — so pressing pause writes
//! `pause_requested` and the run goes on until the action ends (`AMB-D-1002`). What reads the flag is
//! [`crate::ops::automation_report::done`], which is the only place that knows a step has finished,
//! and it takes hold only where the line out of that step leaves the action.
//!
//! **Pausing between tasks is the same request, one task wide** ([`pause_run_before_next_task`],
//! `AMB-D-1019`). An action ends in the middle of a task where the task spans several, so a run is
//! asked instead to stop where it next comes to the built-in that takes a task — before
//! taking one, so a run paused there holds none, and one picked up again goes on to take the next.
//! What reads that flag is [`crate::ops::automation_step::open`], the one place that step is reached.
//! A run standing there before a take that would wait for a task is paused at once instead: it holds
//! no task, so there is nothing to wait for. A run whose round takes no task is asked all the same: it
//! pauses where it comes back to where its round starts, and one that never does runs on to its end.
//!
//! **Canceling is for a paused run** ([`cancel`], `AMB-D-1002`). Nothing is under way then, so it ends
//! the run at once and cuts nothing off. A run still going is refused: pause it first, or force-cancel
//! it ([`stop`]), which ends it where it stands.
//!
//! **A run waiting for room in an action that takes one run at a time** is `running` with nothing
//! under way ([`crate::ops::automation_run::waits_for_room`]). Pausing it takes hold at once, since it
//! is not inside the action, and canceling it is then what canceling any paused run is. The action it
//! waits on is freed by the run inside: by leaving it, by pausing before its next task, or by ending,
//! whichever road that takes. A run paused at the end of an action has left it; one paused on a
//! built-in that waits inside one still holds it, since picking it up goes on from there. Nothing is
//! written for the line, so nothing here has a line to keep: each look reads it off the runs as they
//! stand.
//!
//! **Paused holds its task.** The work is half done and nobody else should take it. Stopping does the
//! opposite — hands the task back to `todo` — because a run that was cut off left no one carrying it.
//! **A round that failed is filed**: a task goes to whoever the automation sends a failed round to
//! ([`crate::model::Automation::failures_to`]), carrying what happened ([`failure_notes`]), and the round's
//! task waits on it. Its own assignee and role are left as they were, so the run that takes it once that
//! task is closed is the one that would have, and starts it from the first step. A run a person
//! canceled gives the task to the human instead, with the report of the step it stopped on.
//! **A round that took a pending start of a role started by a trigger is filed when it fails, and the
//! pending start waits on the task filed** (`AMB-D-1263`): no round takes it until that task is closed.
//! The trigger that wrote it is not stopped.
//!
//! **A launch is paused, picked up and stopped as one** ([`pause_launch`] and the ops beside it). Each
//! acts on every run of the launch still under way, one at a time, through the op for one run — so a
//! pause still waits for the action under way, a cancel is still for a paused run only, and a run
//! paused before its next task is still pointed at the newest saved version when picked up (`AMB-D-1002`,
//! `AMB-D-1015`).
//! Only that launch's runs are touched, never another launch's (`AMB-D-1019`). A paused launch starts no
//! run until it is picked up again. **A launch ends only where a person cancels or stops it**: one with
//! no run under way stays open, and starts a run in a role's free seat once a task turns up for it.
//!
//! **One role of a launch is stopped apart from the rest** ([`hold_launch_role`]): its runs finish the
//! task they are on and take no new one, and its seats stay empty until it is taken up again
//! ([`release_launch_role`]). That is another thing than the launch's own pause, and than a headcount:
//! picking the launch up again leaves the role stopped, and the role is taken up again at the headcount
//! it had.
//!
//! **A crash is told to core, or read at startup.** A step's program that ends before its step has
//! reported is seen by the app that started it, which says so here ([`step_ended`], `AMB-D-961`). An
//! app that went away took its steps with it and can say nothing; what is left is the fact that a
//! run marked `running` cannot be running in a process that no longer exists. So that check is made
//! once, at startup ([`sweep`]), by whoever opens the store. A run waiting in the built-in that waits
//! is the one exception: its wait lives in the store, not a process, so it goes on waiting.

use crate::error::{Error, Result};
use rusqlite::Connection;
use crate::model::{
    ActorKind, AutomationLaunch, AutomationLaunchStatus, AutomationPauseKind, AutomationRun, AutomationRunDef,
    AutomationRunStatus, AutomationRunStepStatus,
    AutomationRunTask, AutomationStoppedReason, AutomationTrigger, FailuresTo, TaskStatus,
};
use crate::run_wording::{FailedTask, Failure, Reached};
use crate::store_engine::{read, record, WriteTx};
use crate::time::Timestamp;

/// **A run that has stopped.**
#[derive(Clone, Debug)]
pub struct Ended {
    pub run: AutomationRun,
}

/// **How a run ended** (`AMB-D-955`) — the status it lands on, and the reason only a failure carries.
///
/// One value rather than a status and a reason side by side, so that a reason on anything but a failure,
/// or a failure with none, is not something a caller can write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// The picture ran out.
    Completed,
    /// It could not get to the end of the picture, for this reason.
    Failed(AutomationStoppedReason),
    /// A person canceled it — a paused run ([`cancel`]), or one still going, forced ([`stop`]).
    Canceled,
}

impl Ending {
    pub fn status(self) -> AutomationRunStatus {
        match self {
            Ending::Completed => AutomationRunStatus::Completed,
            Ending::Failed(_) => AutomationRunStatus::Failed,
            Ending::Canceled => AutomationRunStatus::Canceled,
        }
    }

    pub fn reason(self) -> Option<AutomationStoppedReason> {
        match self {
            Ending::Failed(reason) => Some(reason),
            Ending::Completed | Ending::Canceled => None,
        }
    }

    /// Whether the run was cut off before the picture ran out — the endings that hand the task back.
    fn cut_short(self) -> bool {
        !matches!(self, Ending::Completed)
    }
}

/// What pressing pause did.
#[derive(Clone, Debug)]
pub enum Paused {
    /// The run is still `running`, asked, and stops where it was asked to: at the end of the action
    /// under way, or before it takes its next task.
    Asked(AutomationRun),
    /// Nothing was under way, so it is `paused` already.
    Now(Ended),
}

/// **What picking a paused run up again did** — the run, now `running`, and the step it picks up at.
///
/// `next` is the answer this walked the picture for, handed back so the caller can say so. Opening it
/// is nobody's here: the run is `running` with nothing open, which is what the watch acts on
/// (`AMB-D-945`).
#[derive(Clone, Debug)]
pub struct Resumed {
    pub run: AutomationRun,
    pub next: Box<AutomationRunDef>,
}

/// `<what> '<id>' not found`, the uncoded refusal the automation entities take
/// ([`crate::ops::automation`] says why).
fn not_found(what: &str, id: i64) -> Error {
    Error::not_found(format!("{what} '{id}' not found"))
}

fn live_run(tx: &WriteTx<'_>, run_id: i64) -> Result<AutomationRun> {
    read::automation_run(tx.conn(), run_id)?.ok_or_else(|| not_found("run", run_id))
}

/// Whether a run is still going — the states a pause or a stop has anything to act on.
fn under_way(status: AutomationRunStatus) -> bool {
    matches!(status, AutomationRunStatus::Running | AutomationRunStatus::Paused)
}

// ───────────────────────────── the one cleanup ─────────────────────────────

/// **End a run and hand back the task it was holding.** Every way a run can end comes through here.
///
/// **The step under way ends with it** ([`close_step`]): a run that is over has no step still going.
///
/// **The task goes back to `todo` only when the run was cut short** — failed or canceled. A run that
/// completed left its task wherever its steps put it, which is the outcome somebody asked for; a run
/// that was cut off left it reserved by nobody, and a task held by a run that is gone is one no session
/// will ever pick up.
///
/// **A run does not complete with its task still in progress** (`AMB-D-967`). Reaching the end of the
/// picture that way means nothing closed the task, and a completed run would leave it reserved by
/// nobody. It fails instead, with [`AutomationStoppedReason::LeftTaskOpen`], and the task is handed back
/// as any failure's is.
///
/// **The pending start the run's round held is settled** ([`settle_the_start`], `AMB-D-1263`): let go
/// where the run did not fail, and put back to wait for the failure filed for it where it did.
///
/// **The launch it was started in stays open**, even where it was the last of that launch under way:
/// a launch ends only where a person stops it ([`stop_launch`], [`cancel_launch`]).
///
/// **Its role's oldest runs may go with it** (`ops::automation`'s `let_old_runs_go`), where the role
/// holds more than it keeps, and **the detail of finished runs** that the run log already holds — its
/// role's first, then any other automation's and role's (`ops::automation`'s `let_finished_rounds_go`);
/// its own last round's and the steps no round holds the next time a run ends.
pub fn ended(tx: &WriteTx<'_>, before: AutomationRun, ending: Ending) -> Result<Ended> {
    // Read before the stretch is closed below: whether it was already ended is what says the run
    // handed its task back on the way.
    let stretch = read::automation_run_task_last(tx.conn(), before.id)?;
    let ending = if ending == Ending::Completed && left_open(tx, stretch.as_ref())? {
        Ending::Failed(AutomationStoppedReason::LeftTaskOpen)
    } else {
        ending
    };
    let now = Timestamp::now();
    // Read while the run is still in its seat: once it is written over, it has left the seats.
    let seat = crate::ops::automation_run::seat_of(tx.conn(), &before)?;
    let mut after = before.clone();
    after.status = ending.status();
    after.stopped_reason = ending.reason();
    after.pause_requested = false;
    after.pause_before_next_task = false;
    after.pause_kind = None;
    after.ended_at = Some(now);
    after.updated_at = now;
    crate::ops::emit_update(tx, record::automation_run(&before), record::automation_run(&after))?;

    close_step(tx, before.id, ending, now)?;
    let incident = match ending.cut_short() {
        true => hand_the_task_back(tx, &after, stretch.as_ref(), ending)?,
        false => None,
    };
    close_stretch(tx, stretch.as_ref(), now, incident, incident.and(seat))?;
    settle_the_start(tx, &after, ending, incident)?;
    // The run's last stretch is over with it: it goes to the run log (`WriteTx::record_round`), and so
    // do the steps no stretch holds (`WriteTx::record_loose`).
    if let Some(stretch) = &stretch {
        tx.record_round(after.id, stretch.id);
    }
    tx.record_loose(after.id);
    // Over now, it may be what takes its role past the runs it keeps.
    crate::ops::automation::let_old_runs_go(tx, &after)?;
    // And the rounds of finished runs that the run log holds let their detail go, its role's first.
    crate::ops::automation::let_finished_rounds_go(tx, &after)?;
    Ok(Ended { run: after })
}

/// **Settle the pending start the run's round held** (`AMB-D-1263`) — what a trigger aimed at the run's
/// role, one started by a trigger, wrote and the round took ([`crate::model::AutomationPendingStart`]).
///
/// - **Where the run failed**, the failure is filed in the run's project with no task to wait on it
///   ([`file_the_failure`]) — or, where the round's task was already filed as one (`incident`), that
///   task is the failure — and the pending start waits again, naming that task: no round takes it until
///   the task is closed, as a failed round's task waits on the failure it was filed as. The trigger that
///   wrote it is not stopped; an `idle`, a `tasks` or a `script` writes no other while it is left
///   (`AMB-D-1262`), so the same start is not made over and over.
/// - **Otherwise the round is over** — completed, or canceled by a person, whose stop says the start is
///   not wanted — and the pending start goes with its files
///   ([`crate::ops::automation_run::let_go_of_starts`]).
///
/// A run that holds none — one in a role started by a task, or one that ended before its round took
/// one — is left as it is.
fn settle_the_start(tx: &WriteTx<'_>, run: &AutomationRun, ending: Ending, incident: Option<i64>) -> Result<()> {
    let held = read::automation_pending_starts_taken_by(tx.conn(), run.id)?;
    if held.is_empty() {
        return Ok(());
    }
    if !matches!(ending, Ending::Failed(_)) {
        return crate::ops::automation_run::let_go_of_starts(tx, run.id);
    }
    let filed = match incident {
        Some(filed) => filed,
        None => {
            let line = said(tx, run, ending)?;
            file_the_failure(tx, run, None, &line, ending)?
        }
    };
    for pending in &held {
        crate::ops::automation::pending_start_hold(tx, pending, None, Some(filed))?;
    }
    Ok(())
}

/// **Whether a stretch's task is still in progress** — reserved by the run and not closed by anything
/// since. A stretch with no task in it, or none at all, has nothing left open.
///
/// **A stretch already ended has let its task go** — the run handed it back
/// ([`crate::ops::automation_builtin_hand_back`]) or put it off
/// ([`crate::ops::automation_builtin_defer`]). What it is in now is whoever reserved it since, not
/// this run's to answer for.
///
/// Asked where the run is about to leave the stretch behind: at its end ([`ended`]) and where a step
/// opens the next one ([`crate::ops::automation_step::open`]).
pub fn left_open(tx: &WriteTx<'_>, stretch: Option<&AutomationRunTask>) -> Result<bool> {
    let Some(task_id) = stretch.filter(|s| s.ended_at.is_none()).and_then(|s| s.task_id) else {
        return Ok(false);
    };
    Ok(read::task_status(tx.conn(), task_id)? == Some(TaskStatus::InProgress))
}

/// **Close the step the run was in the middle of**, so its row does not read as still going under a run
/// that is over. A step that had reported is closed already and left alone.
///
/// A crash is the step falling over, so it is `failed`; every other ending cut the step off from
/// outside, so it is `stopped`. It keeps no way out: it never left through one.
///
/// **A clean-room step's room goes with it** (`AMB-D-1226`), once the operation commits
/// ([`WriteTx::let_room_go`]): stopped, canceled, failed or fallen over with the app, nothing it was
/// handed is left on disk. The program in it is ended by whoever started it, and the room is not left
/// for it to clear.
fn close_step(tx: &WriteTx<'_>, run_id: i64, ending: Ending, now: Timestamp) -> Result<()> {
    let Some(before) = read::automation_run_steps_of(tx.conn(), run_id)?.pop() else {
        return Ok(());
    };
    if before.status != AutomationRunStepStatus::Running {
        return Ok(());
    }
    let mut closed = before.clone();
    closed.status = match ending {
        Ending::Failed(AutomationStoppedReason::Crashed) => AutomationRunStepStatus::Failed,
        _ => AutomationRunStepStatus::Stopped,
    };
    closed.ended_at = Some(now);
    closed.updated_at = now;
    crate::ops::emit_update(
        tx,
        record::automation_run_step(&before),
        record::automation_run_step(&closed),
    )?;
    tx.let_room_go(&closed.room);
    Ok(())
}

/// Close the stretch the run was in — at the run's end, and at the end of a round
/// ([`crate::ops::automation_report`]) — naming the task it was filed as where it failed
/// ([`hand_the_task_back`]), and the seat it failed in ([`crate::ops::automation_run::seat_of`]). A
/// stretch already closed is left alone: a run that handed its task back has nothing open.
pub(crate) fn close_stretch(
    tx: &WriteTx<'_>,
    stretch: Option<&AutomationRunTask>,
    now: Timestamp,
    incident: Option<i64>,
    seat: Option<u32>,
) -> Result<()> {
    let Some(before) = stretch.filter(|s| s.ended_at.is_none()) else { return Ok(()) };
    let mut ended = before.clone();
    ended.ended_at = Some(now);
    ended.incident_task_id = incident;
    ended.seat = seat.map(i64::from);
    ended.updated_at = now;
    crate::ops::emit_update(
        tx,
        record::automation_run_task(before),
        record::automation_run_task(&ended),
    )
}

/// Give the task the run was working back, and say on it what became of the run — and, where the round
/// failed, file the failure. Answers the task it was filed as.
///
/// **Only a task the run itself reserved** is handed back: a step takes its task from `todo` to
/// `in_progress` ([`crate::ops::automation_report::take`]), and anything else it is in by now was put
/// there by the work rather than by the reservation. A task somebody finished mid-run does not reopen
/// because the run was then stopped.
///
/// The line is left on a task that is still open, because what a person needs is to know the run is
/// not coming back — and where it got to, so they can judge what is half done. A closed task gets no
/// line and files nothing: nobody reads one there, nothing is left to wait, and the run's history
/// already says how it ended (`AMB-D-963`).
///
/// **A failed round files a task and leaves its own alone** ([`file_the_failure`]). Back in `todo`
/// alone, it is a task any run may take, and the next one takes it at once and falls at the same place.
/// Waiting on the filed task, it is taken by nobody until that one is closed — and then by whoever
/// would have taken it, since its assignee and role are as they were. A run that failed is not picked
/// up again (`AMB-D-961`), so the one that takes it starts at the first step.
///
/// **A run a person canceled gives the task to the human** — the one who launched the run, since a
/// local store knows a launcher only by facet. A person stopped it, so what happens next is theirs to
/// say. What they read there is the report of the step it stopped on, under the line.
///
/// **A stretch already ended handed its task back before the run stopped**
/// ([`crate::ops::automation_builtin_hand_back`]) or put it off
/// ([`crate::ops::automation_builtin_defer`]), so it is not handed back twice. Another run or a
/// session may have reserved it since, and its state and comments are theirs. `stretch` is read before
/// [`ended`] closes it, so this tells that apart from the close the ending itself makes.
fn hand_the_task_back(
    tx: &WriteTx<'_>,
    run: &AutomationRun,
    stretch: Option<&AutomationRunTask>,
    ending: Ending,
) -> Result<Option<i64>> {
    let Some(task_id) = stretch.filter(|s| s.ended_at.is_none()).and_then(|s| s.task_id) else {
        return Ok(None);
    };
    if read::task_status(tx.conn(), task_id)? == Some(TaskStatus::InProgress) {
        crate::ops::task::set_status(tx, task_id, TaskStatus::Todo, ActorKind::Ai)?;
    }
    if crate::ops::comment::task_closed(tx, task_id)? {
        return Ok(None);
    }
    let line = said(tx, run, ending)?;
    match ending {
        Ending::Failed(_) => {
            let filed = file_the_failure(tx, run, Some(task_id), &line, ending)?;
            crate::ops::comment::add_comment(tx, task_id, ActorKind::Ai, &line)?;
            Ok(Some(filed))
        }
        Ending::Canceled => {
            crate::ops::task::set_assignee(tx, task_id, Some(ActorKind::Human), ActorKind::Ai)?;
            match unsaid_report(tx, run)? {
                Some((run_step_id, report)) => {
                    let text = format!("{line}\n\n{report}");
                    crate::ops::comment::add_report_comment(tx, task_id, ActorKind::Ai, &text, run_step_id)?;
                }
                None => {
                    crate::ops::comment::add_comment(tx, task_id, ActorKind::Ai, &line)?;
                }
            }
            Ok(None)
        }
        Ending::Completed => Ok(None),
    }
}

/// **File a failed round** to whoever the automation sends one to ([`FailuresTo`]), and make the
/// round's task wait on it. Answers the task filed. A run with no task (`task_id` `None`) — one whose
/// round took a pending start ([`settle_the_start`]) — is filed in the run's project, with nothing to
/// wait on it: the pending start waits on it instead.
///
/// - **What it says** is why the run failed and the step it got to — the line ([`said`]) as its title —
///   and, in its notes, everything a person or a role it reaches needs to judge what happened
///   ([`failure_notes`], `AMB-D-1139`). Why it went wrong, how to put it right, and whether it is the
///   same fault as another are not Amenbo's to say.
/// - **Who it goes to**: a person is the human assignee; a role is the task's role, worked by the AI.
///   An automation that names nobody — one launched before it had to — or a role that is not its own
///   any more files to the human, since a failure filed to nobody is one nobody reads.
/// - **It is filed in the round's task's project**, so the edge stays inside one project — or, for a run
///   with no task, in the run's own. A role is named only in the run's project, since a task takes a
///   role from its own project's automations.
/// - **It carries the classification the automation is set to file a failed round's task with**
///   ([`crate::model::Automation::failure_values`], `AMB-D-1129`), a value closed since included
///   ([`crate::ops::dimension::carry_over`]), and the time axis's default only where that classification
///   gives none on it. Nothing is copied from the round's task: what a failure is filed under is the
///   person's to say, not Amenbo's to guess. The classification names the automation's project's axes,
///   so it is carried only where the round's task is in that project, as the role is. The launch check
///   refuses an automation whose classification leaves an axis its project requires with no value
///   ([`crate::ops::automation_run::Unmet::FailureAxisEmpty`]), so this task's creation is finished like
///   any other's (`AMB-D-554`), and finishing it failing is an error, not a task left being written.
fn file_the_failure(
    tx: &WriteTx<'_>,
    run: &AutomationRun,
    task_id: Option<i64>,
    line: &str,
    ending: Ending,
) -> Result<i64> {
    let conn = tx.conn();
    let project_id = match task_id {
        Some(task_id) => read::task(conn, task_id)?.and_then(|t| t.project_id),
        None => Some(run.project_id),
    };
    let to = failures_to(tx, run)?;
    let role_id = to.role_id().filter(|_| project_id == Some(run.project_id));
    let notes = failure_notes(tx, run, task_id, ending)?;
    let filed = crate::ops::task::add(
        tx,
        crate::ops::task::NewTask {
            title: line.to_string(),
            project_id,
            due: None,
            start: None,
            priority: None,
            notes,
            created_by_kind: Some(ActorKind::Ai),
            at_binding_id: None,
            made_in: None,
            role_id,
            made_in_run_step_id: None,
        },
    )?;
    let classified: Vec<(i64, i64)> = match read::automation(conn, run.automation_id)? {
        Some(automation) if project_id == Some(run.project_id) => {
            automation.failure_values.iter().map(|v| (v.dimension_id, v.value_id)).collect()
        }
        _ => Vec::new(),
    };
    for &(_, value) in &classified {
        crate::ops::dimension::carry_over(tx, filed.id, value)?;
    }
    if let Some(project_id) = project_id {
        let today = crate::time::today();
        let named: Vec<i64> = classified.iter().map(|&(axis, _)| axis).collect();
        if let Some((_, value)) = crate::ops::task::time_axis_default(conn, project_id, today, &named)? {
            crate::ops::dimension::set(tx, filed.id, value)?;
        }
    }
    let assignee = match role_id {
        Some(_) => ActorKind::Ai,
        None => ActorKind::Human,
    };
    crate::ops::task::set_assignee(tx, filed.id, Some(assignee), ActorKind::Ai)?;
    if let Some(task_id) = task_id {
        crate::ops::dependency::add(tx, task_id, filed.id, Some(ActorKind::Ai))?;
    }
    crate::ops::task::finish_creating(tx, filed.id, ActorKind::Ai)?;
    Ok(filed.id)
}

/// **Who the run's automation sends a failed round to** — read off the automation as it stands, since
/// it is the automation's and not part of a saved version. Nobody, or a role that is no longer one of
/// its own, is the human.
fn failures_to(tx: &WriteTx<'_>, run: &AutomationRun) -> Result<FailuresTo> {
    let conn = tx.conn();
    let named = read::automation(conn, run.automation_id)?.and_then(|a| a.failures_to);
    Ok(match named {
        Some(FailuresTo::Role { role_id }) => {
            match read::automation_role(conn, role_id)? {
                Some(role) if role.automation_id == run.automation_id => FailuresTo::Role { role_id },
                _ => FailuresTo::Human,
            }
        }
        _ => FailuresTo::Human,
    })
}

/// **The notes of a failed round's filed task**, in the language the write was opened in
/// ([`crate::run_wording::failure`]): why the run stopped, the step it stopped on and the report that
/// step left whole — whether or not the step also carried it onto the task — the run, and, where the run
/// had a task, the task and how many times in a row it has stopped ([`stopped_in_a_row`]).
fn failure_notes(tx: &WriteTx<'_>, run: &AutomationRun, task_id: Option<i64>, ending: Ending) -> Result<String> {
    let conn = tx.conn();
    let walked = read::automation_run_steps_of(conn, run.id)?;
    let last = walked.last();
    let def = match last {
        Some(step) => crate::ops::automation_run::def_of(conn, step)?,
        None => None,
    };
    let reached = match (last, &def) {
        (Some(_), Some(def)) => Reached::Step(&def.name),
        (Some(_), None) => Reached::Gone,
        (None, _) => Reached::Nothing,
    };
    let task = match task_id {
        Some(id) => {
            let title = read::task(conn, id)?.map(|t| t.title).unwrap_or_default();
            Some((id, title, stopped_in_a_row(conn, id)?))
        }
        None => None,
    };
    let failure = Failure {
        why: why(ending),
        exit_code: last.and_then(|step| step.exit_code),
        reached,
        step_no: walked.len(),
        report: last.map(|step| step.report.as_str()).filter(|report| !report.trim().is_empty()),
        run: run.id,
        task: task.as_ref().map(|(id, title, streak)| FailedTask { id: *id, title, streak: *streak }),
    };
    Ok(crate::run_wording::failure(tx.language(), &failure))
}

/// **How many times in a row the task has stopped, this time counted** — its stretches that ended
/// filed as a failure ([`crate::model::AutomationRunTask::incident_task_id`]), counted back from the
/// latest until one ended otherwise, and one for the round failing now. The round failing now is not
/// filed yet, and a stretch still open — this one, or another run's — has not ended either way, so
/// neither is counted among them. A failure deleted since names nothing, so the count starts again past
/// it. Only the runs still kept are counted: a run let go past its role's cap took its stretches with it
/// (`ops::automation`'s `let_old_runs_go`). How many there are changes nothing about where the failure
/// is filed (`AMB-D-1139`).
fn stopped_in_a_row(conn: &Connection, task_id: i64) -> Result<usize> {
    let before = read::automation_run_tasks_for_task(conn, task_id)?
        .into_iter()
        .rev()
        .filter(|stretch| stretch.ended_at.is_some())
        .take_while(|stretch| stretch.incident_task_id.is_some())
        .count();
    Ok(before + 1)
}

/// The report of the step the run stopped at, with that execution's id — unless it is empty, or the
/// step already carried it onto the task ([`crate::ops::automation_report::done`]), where a second
/// copy would say the same thing twice.
fn unsaid_report(tx: &WriteTx<'_>, run: &AutomationRun) -> Result<Option<(i64, String)>> {
    let Some(last) = read::automation_run_steps_of(tx.conn(), run.id)?.pop() else {
        return Ok(None);
    };
    if last.report.trim().is_empty() {
        return Ok(None);
    }
    let carried = crate::ops::automation_run::def_of(tx.conn(), &last)?.is_some_and(|def| def.report_to_task);
    Ok((!carried).then_some((last.id, last.report)))
}

/// What the line on the task says: that the run stopped, why, and how far it got — in the language the
/// write was opened in ([`WriteTx::language`], `AMB-D-976`), and kept as that text.
///
/// The run's id is in it because that is the only handle a person has on a run from a task — the two
/// are not linked by a column, and a task that has been round three runs would otherwise say only that
/// one of them stopped.
fn said(tx: &WriteTx<'_>, run: &AutomationRun, ending: Ending) -> Result<String> {
    let walked = read::automation_run_steps_of(tx.conn(), run.id)?;
    let last = walked
        .last()
        .map(|step| crate::ops::automation_run::def_of(tx.conn(), step).ok().flatten());
    let reached = match &last {
        Some(Some(def)) => Reached::Step(&def.name),
        Some(None) => Reached::Gone,
        None => Reached::Nothing,
    };
    Ok(crate::run_wording::stopped(tx.language(), why(ending), reached, run.id))
}

/// The first sentence of that line: what ended the run, as the `auto.say.*` key each ending is worded
/// under.
fn why(ending: Ending) -> &'static str {
    match ending {
        Ending::Failed(AutomationStoppedReason::Crashed) => "crashed",
        Ending::Failed(AutomationStoppedReason::MaxTimes) => "maxTimes",
        Ending::Failed(AutomationStoppedReason::NoAgent) => "noAgent",
        Ending::Failed(AutomationStoppedReason::NoInput) => "noInput",
        Ending::Failed(AutomationStoppedReason::NoWayOn) => "noWayOn",
        Ending::Failed(AutomationStoppedReason::LeftTaskOpen) => "leftTaskOpen",
        Ending::Failed(AutomationStoppedReason::FailedCheck) => "failedCheck",
        Ending::Failed(AutomationStoppedReason::Halted) => "halted",
        Ending::Canceled => "canceled",
        Ending::Completed => "completed",
    }
}

// ───────────────────────────── pause, resume, stop ─────────────────────────────

/// **Ask a run to pause.** It stops at the end of the action under way, not in the middle of one —
/// nor between two steps of one (`AMB-D-1002`).
///
/// **A run waiting for room in an action that takes one run at a time is paused at once**
/// ([`Paused::Now`]): it has not gone into the action, so there is nothing under way to wait out, and
/// it leaves the line. Picked up again, it comes back to the place it had
/// ([`crate::ops::automation_run::room_for`]).
pub fn pause(tx: &WriteTx<'_>, run_id: i64) -> Result<Paused> {
    let before = live_run(tx, run_id)?;
    match before.status {
        AutomationRunStatus::Running => {
            if before.pause_requested {
                return Ok(Paused::Asked(before));
            }
            if crate::ops::automation_run::waits_for_room(tx.conn(), run_id)?.is_some() {
                return Ok(Paused::Now(settle(tx, before, AutomationPauseKind::EndOfAction)?));
            }
            let now = Timestamp::now();
            let mut after = before.clone();
            after.pause_requested = true;
            after.updated_at = now;
            crate::ops::emit_update(
                tx,
                record::automation_run(&before),
                record::automation_run(&after),
            )?;
            Ok(Paused::Asked(after))
        }
        AutomationRunStatus::Paused => Ok(Paused::Now(Ended { run: before })),
        other => Err(Error::invalid(format!(
            "run '{run_id}' is {}, and only a run still going can be paused",
            other.as_str()
        ))),
    }
}

/// **Ask a run to pause before it takes its next task** (`AMB-D-1019`). It finishes the task it is on
/// and pauses where it next comes to where the round of its seat's role starts
/// ([`crate::ops::automation_run::round_starts_at`]) — for a round that starts by taking a task, the
/// built-in that takes one — without taking it.
///
/// A run standing there before a take that would wait for a task, or waiting for room in the action
/// that step is the first of, is paused at once ([`Paused::Now`]): it holds no task, and its next look
/// would only pause it. A run already asked for either pause is answered as it stands, still asked: the
/// request is not taken back, and one asked to pause at the end of its action stops sooner. **A run
/// whose round takes no task is asked all the same** — one of a role started by a trigger: it pauses
/// where it comes back to where its round starts
/// ([`crate::ops::automation_run::round_starts_at`]), and one that comes to its end first ends.
pub fn pause_run_before_next_task(tx: &WriteTx<'_>, run_id: i64) -> Result<Paused> {
    let before = live_run(tx, run_id)?;
    match before.status {
        AutomationRunStatus::Running => {
            if before.pause_requested || before.pause_before_next_task {
                return Ok(Paused::Asked(before));
            }
            if waits_to_take_a_task(tx.conn(), run_id)? {
                return Ok(Paused::Now(settle(tx, before, AutomationPauseKind::BeforeNextTask)?));
            }
            let mut after = before.clone();
            after.pause_before_next_task = true;
            after.updated_at = Timestamp::now();
            crate::ops::emit_update(tx, record::automation_run(&before), record::automation_run(&after))?;
            Ok(Paused::Asked(after))
        }
        AutomationRunStatus::Paused => Ok(Paused::Now(Ended { run: before })),
        other => Err(Error::invalid(format!(
            "run '{run_id}' is {}, and only a run still going can be paused",
            other.as_str()
        ))),
    }
}

/// **Pause every run of an automation that stands waiting to take a task** — what a person stopping
/// the automation pauses at once ([`crate::ops::automation::stop`]). Each holds no task, so it pauses
/// before its next task, as [`pause_run_before_next_task`] pauses one. A run anywhere else goes on.
pub(crate) fn pause_the_waiting(tx: &WriteTx<'_>, automation_id: i64) -> Result<Vec<AutomationRun>> {
    let mut paused = Vec::new();
    for run_id in read::automation_run_ids_under_way(tx.conn(), automation_id)? {
        let run = live_run(tx, run_id)?;
        if run.status == AutomationRunStatus::Running && waits_to_take_a_task(tx.conn(), run_id)? {
            paused.push(settle(tx, run, AutomationPauseKind::BeforeNextTask)?.run);
        }
    }
    Ok(paused)
}

/// **Whether the automation a run belongs to is stopped** ([`crate::model::Automation::stopped`]) — where
/// the run, about to take its next task, pauses instead.
pub(crate) fn automation_stopped(conn: &Connection, run: &AutomationRun) -> Result<bool> {
    Ok(read::automation(conn, run.automation_id)?.is_some_and(|a| a.stopped))
}

/// Whether this run stands where it takes its next task ([`crate::ops::automation_run::takes_its_task_at`])
/// — before a take that would wait for one, or waiting for room in the action it is the first step of.
fn waits_to_take_a_task(conn: &Connection, run_id: i64) -> Result<bool> {
    use crate::ops::automation_run::{is_waiting, next_def, takes_its_task_at, waits_for_room, Waiting};
    let Waiting::Step(def) = next_def(conn, run_id)? else { return Ok(false) };
    Ok(takes_its_task_at(conn, run_id, &def)?
        && (is_waiting(conn, run_id)? || waits_for_room(conn, run_id)?.is_some()))
}

/// **Whether asking a run to pause before its next task would do anything** (`AMB-D-1019`): it is
/// `running`, and it is asked for neither pause yet. A run whose round takes no task is asked too
/// ([`pause_run_before_next_task`]).
pub fn pauses_before_next_task(run: &AutomationRun) -> bool {
    run.status == AutomationRunStatus::Running && !run.pause_requested && !run.pause_before_next_task
}

/// Whether this step is the built-in that takes a task.
pub(crate) fn takes_a_task(def: &AutomationRunDef) -> bool {
    def.builtin.as_deref() == Some(crate::ops::automation_builtin_take::TAKE_TASK.key)
}

/// Put a run into `paused`: it keeps the task it is working.
///
/// It does not go through [`ended`], and the difference is the whole point — a paused run has not
/// ended. `ended_at` stays empty, the task stays reserved, and nothing is written on it, because there
/// is nothing to tell somebody yet.
///
/// **The caller says which pause this is**, and the run keeps it (`AMB-D-1015`): the requests are
/// cleared here, so they no longer tell. It is the pause that took hold — a run asked for both stops
/// at whichever it reaches first.
pub fn settle(tx: &WriteTx<'_>, before: AutomationRun, kind: AutomationPauseKind) -> Result<Ended> {
    let now = Timestamp::now();
    let mut after = before.clone();
    after.status = AutomationRunStatus::Paused;
    after.pause_requested = false;
    after.pause_before_next_task = false;
    after.pause_kind = Some(kind);
    after.updated_at = now;
    crate::ops::emit_update(tx, record::automation_run(&before), record::automation_run(&after))?;
    Ok(Ended { run: after })
}

/// **Pick a paused run up again** — how depends on which pause it stopped at (`AMB-D-1015`).
///
/// - **Paused before its next task**, it holds no task, so it is pointed at the automation's newest
///   saved version, as a launch reads it, with `default_agent` as the default it reads it with, and
///   starts where the round of its seat's role starts on that version
///   ([`crate::ops::automation_run::move_to_newest`]). The version is checked as a launch checks it, with
///   `startable`, `models` and `default_agent` as [`crate::ops::automation_run::Launcher`] takes them; one
///   that does not pass is refused, and the run stays paused.
/// - **Paused at the end of an action**, it goes on from the version it points at, at the step the way
///   out the last step left through leads to — never from the automation as it stands now, since it may
///   be in the middle of a task and the step it stood at may be gone from it. A run whose version leads
///   nowhere from there fails rather than resumes. A run paused before the pause was kept on it (`None`) is
///   taken as this one: it may hold a task as well.
pub fn resume(
    tx: &WriteTx<'_>,
    run_id: i64,
    startable: Option<&[String]>,
    models: &crate::ops::automation_run::ModelsHere,
    default_agent: Option<&str>,
) -> Result<Resumed> {
    let mut before = live_run(tx, run_id)?;
    if before.status != AutomationRunStatus::Paused {
        return Err(Error::invalid(format!(
            "run '{run_id}' is {}, and only a paused one is picked up again",
            before.status.as_str()
        )));
    }
    let next = match before.pause_kind {
        Some(AutomationPauseKind::BeforeNextTask) => {
            let (moved, entry) =
                crate::ops::automation_run::move_to_newest(tx, &before, startable, models, default_agent)?;
            before = moved;
            entry
        }
        Some(AutomationPauseKind::EndOfAction) | None => match next_after_the_pause(tx.conn(), &before)? {
            Some(next) => next,
            None => {
                ended(tx, before, Ending::Failed(AutomationStoppedReason::NoWayOn))?;
                return Err(Error::invalid(format!(
                    "run '{run_id}' cannot go on: what followed the step it paused after is no longer \
                     in the picture, so it has failed"
                )));
            }
        },
    };
    let now = Timestamp::now();
    let mut after = before.clone();
    after.status = AutomationRunStatus::Running;
    after.pause_kind = None;
    after.updated_at = now;
    if after.started_at.is_none() {
        after.started_at = Some(now);
    }
    crate::ops::emit_update(tx, record::automation_run(&before), record::automation_run(&after))?;
    Ok(Resumed { run: after, next: Box::new(next) })
}

/// The step a paused run opens next: the one the last finished step's way out leads to.
///
/// **A run paused before its first step opened starts where its round starts.** That is a run whose
/// round starts at a built-in waiting for something to turn up (`AMB-D-969`): waiting writes nothing, so
/// the pause took hold with no step behind it.
fn next_after_the_pause(
    conn: &Connection,
    run: &AutomationRun,
) -> Result<Option<AutomationRunDef>> {
    let Some(last) = read::automation_run_steps_of(conn, run.id)?.pop() else {
        return crate::ops::automation_run::entry_def(conn, run.id);
    };
    let Some(def) = crate::ops::automation_run::def_of(conn, &last)? else { return Ok(None) };
    Ok(match crate::ops::automation_run::onward(conn, &def, last.exit_id)? {
        crate::ops::automation_run::Onward::Go { def, .. } => Some(*def),
        _ => None,
    })
}

/// **Cancel a paused run** (`AMB-D-1002`) — it ends [`Ending::Canceled`], through the same cleanup as
/// any other ending.
///
/// **Only a paused run is canceled here.** Nothing is under way in one, so ending it cuts no work off.
/// A run still going is refused with the two ways on: pause it and cancel it once it has stopped, or
/// force-cancel it ([`stop`]) and have it end where it stands.
pub fn cancel(tx: &WriteTx<'_>, run_id: i64) -> Result<Ended> {
    let before = live_run(tx, run_id)?;
    match before.status {
        AutomationRunStatus::Paused => ended(tx, before, Ending::Canceled),
        AutomationRunStatus::Running => Err(Error::invalid(format!(
            "run '{run_id}' is running, and only a paused run is canceled. Pause it first \
             (`automation pause {run_id}`) and cancel it once it has stopped, or force-cancel it to \
             end it where it stands (`automation cancel {run_id} --force`)"
        ))),
        other => Err(Error::invalid(format!(
            "run '{run_id}' is {} — it is over already",
            other.as_str()
        ))),
    }
}

/// **Stop a run now** — the force-cancel (`AMB-D-1002`): the terminal is closed wherever it is, and
/// the cleanup runs.
///
/// This is what a person presses when waiting for the action under way will not do —
/// [`Ending::Canceled`], where a paused run is canceled by [`cancel`] instead. It is also the door the
/// watch comes through when a run has nowhere left to go, naming the failure. A run is not completed
/// from here: that is the picture running out.
///
/// A script step's program is not reached from here, which only writes: the app that started it sees
/// its step is no longer running and stops it with every process it started
/// ([`crate::ops::automation_script::wait`]).
pub fn stop(tx: &WriteTx<'_>, run_id: i64, ending: Ending) -> Result<Ended> {
    if ending == Ending::Completed {
        return Err(Error::invalid(format!(
            "run '{run_id}' is completed by running out of picture, not by being stopped"
        )));
    }
    let before = live_run(tx, run_id)?;
    if !under_way(before.status) {
        return Err(Error::invalid(format!(
            "run '{run_id}' is {} — it is over already",
            before.status.as_str()
        )));
    }
    ended(tx, before, ending)
}

// ───────────────────────────── a launch, taken as one ─────────────────────────────

/// **What acting on a launch did** — the launch as it stands now, each run of it that was acted on,
/// as that run stands now, and each trigger switched off with it ([`stop_launch_and_its_triggers`]),
/// as that trigger stands now.
#[derive(Clone, Debug)]
pub struct LaunchActed {
    pub launch: AutomationLaunch,
    pub runs: Vec<AutomationRun>,
    pub triggers_off: Vec<AutomationTrigger>,
}

fn live_launch(tx: &WriteTx<'_>, launch_id: i64) -> Result<AutomationLaunch> {
    read::automation_launch(tx.conn(), launch_id)?.ok_or_else(|| not_found("launch", launch_id))
}

/// A launch that has ended is refused by every op that acts on one: nothing of it is under way.
fn going(launch: &AutomationLaunch, doing: &str) -> Result<()> {
    match launch.status {
        AutomationLaunchStatus::Ended => {
            Err(Error::invalid(format!("launch '{}' has ended, and only a launch still going can be {doing}", launch.id)))
        }
        AutomationLaunchStatus::Running | AutomationLaunchStatus::Paused => Ok(()),
    }
}

/// Write a launch's status — `ended` with the time it ended. One already there is answered as it stands.
fn set_launch_status(
    tx: &WriteTx<'_>,
    before: AutomationLaunch,
    status: AutomationLaunchStatus,
) -> Result<AutomationLaunch> {
    if before.status == status {
        return Ok(before);
    }
    let now = Timestamp::now();
    let mut after = before.clone();
    after.status = status;
    if status == AutomationLaunchStatus::Ended {
        after.ended_at = Some(now);
    }
    after.updated_at = now;
    crate::ops::emit_update(tx, record::automation_launch(&before), record::automation_launch(&after))?;
    Ok(after)
}

/// **Pause a launch** — ask each of its runs still going to pause ([`pause`]), and start no run in it
/// until it is picked up again. A run settles at the end of the action under way, as one paused alone
/// does (`AMB-D-1002`); one already paused is left as it is. A launch already paused is answered as it
/// stands, and one that has ended is refused.
pub fn pause_launch(tx: &WriteTx<'_>, launch_id: i64) -> Result<LaunchActed> {
    let before = live_launch(tx, launch_id)?;
    going(&before, "paused")?;
    let mut runs = Vec::new();
    for run_id in read::automation_launch_run_ids_under_way(tx.conn(), launch_id)? {
        runs.push(match pause(tx, run_id)? {
            Paused::Asked(run) => run,
            Paused::Now(ended) => ended.run,
        });
    }
    let launch = set_launch_status(tx, before, AutomationLaunchStatus::Paused)?;
    Ok(LaunchActed { launch, runs, triggers_off: Vec::new() })
}

/// **Pause a launch before each of its runs takes its next task** (`AMB-D-1019`) — ask each run still
/// going to ([`pause_run_before_next_task`]), and start no run in it until it is picked up again. Only
/// this launch's runs are asked, a run whose round takes no task among them.
pub fn pause_launch_before_next_task(tx: &WriteTx<'_>, launch_id: i64) -> Result<LaunchActed> {
    let before = live_launch(tx, launch_id)?;
    going(&before, "paused")?;
    let mut runs = Vec::new();
    for run_id in read::automation_launch_run_ids_under_way(tx.conn(), launch_id)? {
        runs.push(match pause_run_before_next_task(tx, run_id)? {
            Paused::Asked(run) => run,
            Paused::Now(ended) => ended.run,
        });
    }
    let launch = set_launch_status(tx, before, AutomationLaunchStatus::Paused)?;
    Ok(LaunchActed { launch, runs, triggers_off: Vec::new() })
}

/// **Pick a launch up again** — each of its paused runs is picked up as one alone is ([`resume`]), by
/// the pause it stopped at (`AMB-D-1015`), and a run still asked to pause is asked no longer. The launch
/// is running again, and starts runs where there is room. A launch already running is answered as it
/// stands, and one that has ended is refused.
///
/// A run that cannot be picked up refuses the whole launch, as it refuses alone, and nothing is
/// written. `startable`, `models` and `default_agent` are a launch's
/// ([`crate::ops::automation_run::Launcher`]), for the runs pointed at the newest saved version.
pub fn resume_launch(
    tx: &WriteTx<'_>,
    launch_id: i64,
    startable: Option<&[String]>,
    models: &crate::ops::automation_run::ModelsHere,
    default_agent: Option<&str>,
) -> Result<LaunchActed> {
    let before = live_launch(tx, launch_id)?;
    going(&before, "picked up again")?;
    let mut runs = Vec::new();
    for run_id in read::automation_launch_run_ids_under_way(tx.conn(), launch_id)? {
        let run = live_run(tx, run_id)?;
        match run.status {
            AutomationRunStatus::Paused => runs.push(resume(tx, run_id, startable, models, default_agent)?.run),
            AutomationRunStatus::Running if run.pause_requested || run.pause_before_next_task => {
                let mut after = run.clone();
                after.pause_requested = false;
                after.pause_before_next_task = false;
                after.updated_at = Timestamp::now();
                crate::ops::emit_update(tx, record::automation_run(&run), record::automation_run(&after))?;
                runs.push(after);
            }
            _ => {}
        }
    }
    let launch = set_launch_status(tx, before, AutomationLaunchStatus::Running)?;
    Ok(LaunchActed { launch, runs, triggers_off: Vec::new() })
}

/// **What stopping one role of a launch did** — the role's row for the launch as it stands now, and each
/// run of it that was ended where it stood waiting to take a task.
#[derive(Clone, Debug)]
pub struct RoleHeld {
    pub role: crate::model::AutomationLaunchRole,
    pub runs: Vec<AutomationRun>,
}

/// **Stop one role of a launch taking tasks — "stop once the task is done"**
/// ([`crate::model::AutomationLaunchRole::held`]). Each run of the role finishes the task it is on and
/// takes no new one: it ends as it comes to take its next task, as a seat still to go does
/// ([`crate::ops::automation_step::Opened::LetGo`]). Its seats stay empty while the role is stopped.
/// A run of it standing waiting to take a task holds none, so it ends at once.
///
/// **Apart from the headcount**, which stays as it was (`AMB-D-1124`): taken up again
/// ([`release_launch_role`]), the role fills its seats back up to it. Apart from the launch's own pause
/// too ([`pause_launch_before_next_task`]): picking the launch up again leaves a role stopped as it was.
///
/// A role already stopped is answered as it stands. Refused for a launch that has ended, for one paused
/// as a whole — every role takes no task then, and the role is stopped or taken up once the launch runs
/// again — and for a role the newest saved version of its automation does not hold. Nothing is written
/// then.
pub fn hold_launch_role(tx: &WriteTx<'_>, launch_id: i64, role_id: i64) -> Result<RoleHeld> {
    let (launch, role) = role_of_a_running_launch(tx, launch_id, role_id, "stopped")?;
    let row = crate::ops::automation_run::launch_role_write(tx, &launch, &role, |r| r.held = true)?;
    let mut runs = Vec::new();
    for run_id in read::automation_launch_run_ids_under_way(tx.conn(), launch_id)? {
        let run = live_run(tx, run_id)?;
        if run.status == AutomationRunStatus::Running
            && waits_to_take_a_task(tx.conn(), run_id)?
            && crate::ops::automation_run::role_held(tx.conn(), &run)?
        {
            runs.push(ended(tx, run, Ending::Completed)?.run);
        }
    }
    Ok(RoleHeld { role: row, runs })
}

/// **Take one role of a launch up again** — its seats are free again up to its headcount, and the app's
/// look starts a run into one where the role has a task to take
/// ([`crate::ops::automation_run::top_up`]). The headcount is the one it was stopped at.
///
/// A role not stopped is answered as it stands. Refused as [`hold_launch_role`] is.
pub fn release_launch_role(
    tx: &WriteTx<'_>,
    launch_id: i64,
    role_id: i64,
) -> Result<crate::model::AutomationLaunchRole> {
    let (launch, role) = role_of_a_running_launch(tx, launch_id, role_id, "taken up again")?;
    crate::ops::automation_run::launch_role_write(tx, &launch, &role, |r| r.held = false)
}

/// A launch neither ended nor paused, and one role of the newest saved version of its automation — what
/// stopping a role, or taking it up again, is asked of.
fn role_of_a_running_launch(
    tx: &WriteTx<'_>,
    launch_id: i64,
    role_id: i64,
    doing: &str,
) -> Result<(AutomationLaunch, crate::model::AutomationRole)> {
    let (launch, role) = crate::ops::automation_run::launch_role(tx.conn(), launch_id, role_id)?;
    if launch.status == AutomationLaunchStatus::Paused {
        return Err(Error::invalid(format!(
            "launch '{launch_id}' is paused as a whole, and a role of it is {doing} only while it runs — \
             pick the launch up again first"
        )));
    }
    Ok((launch, role))
}

/// **Cancel a paused launch** (`AMB-D-1002`) — each of its runs is canceled as one alone is ([`cancel`]),
/// and the launch ends, its automation no longer waiting for a task to start a run on.
///
/// **Only a launch none of whose runs is running is canceled here**, for the reason a running run is not:
/// pause the launch and cancel it once its runs have stopped, or stop it ([`stop_launch`]). The refusal
/// names the runs still running, and nothing is written.
pub fn cancel_launch(tx: &WriteTx<'_>, launch_id: i64) -> Result<LaunchActed> {
    let before = live_launch(tx, launch_id)?;
    going(&before, "canceled")?;
    let under_way = read::automation_launch_run_ids_under_way(tx.conn(), launch_id)?;
    let mut running = Vec::new();
    for run_id in &under_way {
        if live_run(tx, *run_id)?.status == AutomationRunStatus::Running {
            running.push(run_id.to_string());
        }
    }
    if !running.is_empty() {
        return Err(Error::invalid(format!(
            "launch '{launch_id}' has run(s) still running ({}), and only a launch whose runs have all \
             stopped is canceled. Pause it first and cancel it once they have stopped, or force-cancel it \
             to end them where they stand",
            running.join(", ")
        )));
    }
    let mut runs = Vec::new();
    for run_id in under_way {
        runs.push(cancel(tx, run_id)?.run);
    }
    let launch = close_launch(tx, launch_id)?;
    Ok(LaunchActed { launch, runs, triggers_off: Vec::new() })
}

/// **Stop a launch now** — the force-cancel (`AMB-D-1002`): each run still going ends where it stands
/// ([`stop`], [`Ending::Canceled`]), and the launch ends. The triggers that lead to it are left as
/// they are, so the next one to fire opens a fresh launch.
pub fn stop_launch(tx: &WriteTx<'_>, launch_id: i64) -> Result<LaunchActed> {
    let before = live_launch(tx, launch_id)?;
    going(&before, "stopped")?;
    let mut runs = Vec::new();
    for run_id in read::automation_launch_run_ids_under_way(tx.conn(), launch_id)? {
        runs.push(stop(tx, run_id, Ending::Canceled)?.run);
    }
    let launch = close_launch(tx, launch_id)?;
    Ok(LaunchActed { launch, runs, triggers_off: Vec::new() })
}

/// **Stop a launch now, and switch off the triggers that lead to it** (`AMB-D-1275`) — [`stop_launch`],
/// and in the same write each trigger [`crate::ops::automation_run::launch_triggers`] reads is switched
/// off ([`crate::ops::automation::trigger_set_enabled`]), so none opens a fresh launch. A launch that
/// cannot be stopped switches nothing off.
///
/// Only a person stopping the launch switches them off: a run that fails leaves its triggers on
/// (`AMB-D-1263`).
pub fn stop_launch_and_its_triggers(tx: &WriteTx<'_>, launch_id: i64) -> Result<LaunchActed> {
    let mut acted = stop_launch(tx, launch_id)?;
    for trigger in crate::ops::automation_run::launch_triggers(tx.conn(), launch_id)? {
        acted.triggers_off.push(crate::ops::automation::trigger_set_enabled(tx, trigger.id, false)?);
    }
    Ok(acted)
}

/// End a launch a person canceled or stopped, its runs ended already: nothing starts a run in the
/// launch again.
fn close_launch(tx: &WriteTx<'_>, launch_id: i64) -> Result<AutomationLaunch> {
    set_launch_status(tx, live_launch(tx, launch_id)?, AutomationLaunchStatus::Ended)
}

/// **Say a failed run has been seen** (`AMB-D-955`). It leaves the top of the runs tab for the
/// history under it; nothing else about the run changes.
///
/// Only a failure is acknowledged: a completed or canceled run needs nobody, and one still going is
/// not over. Acknowledging one that already is answers it as it stands rather than moving the time,
/// or who set it.
///
/// A person or their AI may say it, and which one did is kept beside the time (`AMB-D-989`): an AI
/// acts for the person, and the mark is only worth reading if it says whose it is.
pub fn acknowledge(tx: &WriteTx<'_>, run_id: i64, by: ActorKind) -> Result<AutomationRun> {
    let before = live_run(tx, run_id)?;
    if before.status != AutomationRunStatus::Failed {
        return Err(Error::invalid(format!(
            "run '{run_id}' is {}, and only a failed run is acknowledged",
            before.status.as_str()
        )));
    }
    if before.acknowledged_at.is_some() {
        return Ok(before);
    }
    let now = Timestamp::now();
    let mut after = before.clone();
    after.acknowledged_at = Some(now);
    after.acknowledged_by_kind = Some(by);
    after.updated_at = now;
    crate::ops::emit_update(tx, record::automation_run(&before), record::automation_run(&after))?;
    Ok(after)
}

/// **The program carrying out a step ended before the step reported** (`AMB-D-961`), so the run
/// fails as a crash now rather than standing at `running` until the next startup's [`sweep`].
///
/// It answers `None` where there is nothing to end, and each of those is an ordinary way for a
/// step's program to go:
///
/// - **the step reported first** — an agent that types `step-done` and then exits;
/// - **the run has moved past it** — the program of a step before the one the run is on;
/// - **the run is over** — its step was closed as it ended ([`ended`]), and the app ends the terminal
///   of a run that is over, so the program ends after it.
///
/// A run asked to pause fails too: pausing waits for the action under way to end, and this step never
/// will.
pub fn step_ended(tx: &WriteTx<'_>, run_step_id: i64) -> Result<Option<Ended>> {
    let Some(step) = read::automation_run_step(tx.conn(), run_step_id)? else { return Ok(None) };
    if step.status != AutomationRunStepStatus::Running {
        return Ok(None);
    }
    let run = live_run(tx, step.run_id)?;
    if !under_way(run.status) {
        return Ok(None);
    }
    let latest = read::automation_run_steps_of(tx.conn(), run.id)?.last().map(|one| one.id);
    if latest != Some(step.id) {
        return Ok(None);
    }
    ended(tx, run, Ending::Failed(AutomationStoppedReason::Crashed)).map(Some)
}

/// **Keep what an agent's step had on its terminal as its run failed**, on the step
/// ([`crate::model::AutomationRunStep::output_tail`]) — so the round that fell can still be read from
/// the task it was filed as once its terminal is gone: closed with its pane, or with the app.
///
/// `screen` is the terminal's screen as it stood, one row per line. The ends of its lines and the
/// empty rows under the last one are taken off, and only its last
/// [`crate::ops::automation_script::TAIL_BYTES`] are kept. `code` is what the step's program exited
/// with, where it ended by itself and that was heard — kept beside the screen
/// ([`crate::model::AutomationRunStep::exit_code`]), so the terminal can say how its program ended
/// once it is gone.
///
/// It answers whether it wrote. It writes nothing where the run did not fail — a step's terminal is
/// also ended by the next step taking its place, and by a run completed or canceled — where the step
/// is not the run's last, where it is still under way, or where the step already keeps a tail: a
/// script's is what its program printed, written as it ended (`AMB-D-1016`).
pub fn keep_failed_screen(tx: &WriteTx<'_>, run_step_id: i64, screen: &str, code: Option<i64>) -> Result<bool> {
    let Some(step) = read::automation_run_step(tx.conn(), run_step_id)? else { return Ok(false) };
    if step.status == AutomationRunStepStatus::Running || !step.output_tail.is_empty() {
        return Ok(false);
    }
    let Some(run) = read::automation_run(tx.conn(), step.run_id)? else { return Ok(false) };
    if run.status != AutomationRunStatus::Failed {
        return Ok(false);
    }
    let latest = read::automation_run_steps_of(tx.conn(), run.id)?.last().map(|one| one.id);
    if latest != Some(step.id) {
        return Ok(false);
    }
    let kept = screen_as_kept(screen);
    if kept.is_empty() {
        return Ok(false);
    }
    let mut after = step.clone();
    after.output_tail = kept;
    after.exit_code = code;
    after.updated_at = Timestamp::now();
    crate::ops::emit_update(tx, record::automation_run_step(&step), record::automation_run_step(&after))?;
    Ok(true)
}

/// A terminal's screen as [`keep_failed_screen`] keeps it: each line without the spaces after its
/// text, no empty rows under the last line, and its last
/// [`crate::ops::automation_script::TAIL_BYTES`] at most, cut where a character begins.
fn screen_as_kept(screen: &str) -> String {
    let lines: Vec<&str> = screen.lines().map(str::trim_end).collect();
    let mut text = lines.join("\n");
    text.truncate(text.trim_end().len());
    let cap = crate::ops::automation_script::TAIL_BYTES;
    if text.len() <= cap {
        return text;
    }
    let mut from = text.len() - cap;
    while !text.is_char_boundary(from) {
        from += 1;
    }
    text[from..].to_string()
}

/// **The runs this machine was in the middle of when it last shut down.**
///
/// Run at startup, before anything else touches a run. A `running` row is one from a process that is
/// gone: a terminal does not outlive the app that drew it. Each fails as a crash, which hands back its
/// task and says so on it.
///
/// **A run waiting in the built-in that waits is left as it is** ([`stranded`]): nothing it does lives in
/// a process. When its wait ends is read off the store, so it goes on waiting through the restart, still
/// counted against its role's headcount and the launch's cap (`AMB-D-1145`), and the first look after
/// the start ends the wait where its time has passed ([`crate::ops::automation_builtin::due`]).
///
/// It answers what it stopped, in id order, so a face can say how many runs did not survive the
/// restart rather than leaving somebody to notice on their own.
///
/// **A run waiting for room in an action fails with the rest**: it is `running` too, and its line is
/// read off the runs, not kept, so there is no line to clear. A paused run is left as it is — one
/// paused inside an action still holds it after the restart, and one paused while waiting comes back
/// to its place when it is picked up.
pub fn sweep(tx: &WriteTx<'_>) -> Result<Vec<AutomationRun>> {
    let caught = stranded(tx.conn())?;
    let mut stopped = Vec::with_capacity(caught.len());
    for id in caught {
        let Some(run) = read::automation_run(tx.conn(), id)? else { continue };
        stopped.push(
            ended(tx, run, Ending::Failed(AutomationStoppedReason::Crashed))?.run,
        );
    }
    Ok(stopped)
}

/// **The runs a startup's [`sweep`] stops**, in id order: every `running` one but those waiting in the
/// built-in that waits ([`crate::ops::automation_builtin::waiting_in`]). Read apart so the store can
/// declare the runs it is about to write before it writes them.
pub fn stranded(conn: &Connection) -> Result<Vec<i64>> {
    let mut caught = Vec::new();
    for id in read::automation_run_ids_running(conn)? {
        if crate::ops::automation_builtin::waiting_in(conn, id)?.is_none() {
            caught.push(id);
        }
    }
    Ok(caught)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AttachmentTarget, Automation, AutomationPortKind, ERROR_EXIT};
    use crate::ops::automation::{self, EdgeTarget, NewAutomation};
    use crate::ops::automation_report::{done, Next};
    use crate::ops::automation_run::{launch_past_the_task_checks as launch, Launcher};
    use crate::ops::automation_step::{Opened, Opening};
    use crate::ops::test_support::open;
    use crate::lifecycle::name::{COMMENT_ADDED, TASK_ASSIGNED, TASK_STATUS_CHANGED};
    use crate::ops::test_support::{by_ai, events_after, outbox_head};
    use crate::ops::test_support::{
        exit_id, mk_exit, mk_out, mk_placed, mk_project, mk_task_in, way_out, with_tx, with_tx_in,
    };


    /// The picture these tests walk: a spot that takes a task and goes on to a second, and the second
    /// closing the run. `back` gives the second a way round to itself, capped at one turn — a way back
    /// into the spot that takes a task would begin a fresh stretch, which is the one case the limit
    /// deliberately does not count.
    struct Picture {
        automation: Automation,
        project: i64,
        first: crate::model::AutomationPlacement,
        second: crate::model::AutomationPlacement,
    }

    fn picture(tx: &WriteTx<'_>, back: bool) -> Picture {
        let project = mk_project(tx, "amenbo");
        let automation = automation::add(
            tx,
            project,
            NewAutomation { name: "1件やりきる".into(), failures_to: Some(crate::model::FailuresTo::Human), ..Default::default() },
        )
        .expect("add automation");
        let (first_action, first) = mk_placed(tx, &automation, "調べる", "look", "claude");
        let (second_action, second) = mk_placed(tx, &automation, "直す", "fix", "claude");
        mk_out(tx, &first_action, None, "タスク", AutomationPortKind::TaskTake, true);
        let on = crate::model::AutomationPictureOwner::Automation;
        automation::edge_add(tx, on, first.id, None, EdgeTarget::Go(second.id), None)
            .expect("onward");
        if back {
            mk_exit(tx, &second_action, "again");
            automation::edge_add(
                tx,
                on,
                second.id,
                Some("again"),
                EdgeTarget::Go(second.id),
                Some(1),
            )
            .expect("back");
        }
        automation::edge_add(tx, on, second.id, None, EdgeTarget::Done, None).expect("closes");
        crate::ops::test_support::start_at(tx, automation.id, first.id);
        Picture { automation, project, first, second }
    }

    fn a_run(tx: &WriteTx<'_>, automation: &Automation) -> AutomationRun {
        let startable = vec!["claude".to_string()];
        let by = Launcher {
            default_agent: None,
            startable: Some(&startable),
            models: crate::ops::automation_run::nothing_asked(),
            workspace_open: Some(true),
            by: Some(ActorKind::Ai),
        };
        launch(tx, automation.id, &by).expect("launch")
    }

    fn def_of(
        tx: &WriteTx<'_>,
        run: &AutomationRun,
        placement: &crate::model::AutomationPlacement,
    ) -> AutomationRunDef {
        crate::ops::automation_run::current_defs(tx.conn(), run.id)
            .expect("defs")
            .into_iter()
            .find(|d| d.placement_id == Some(placement.id))
            .expect("the spot's step")
    }

    fn opened(
        tx: &WriteTx<'_>,
        run: &AutomationRun,
        placement: &crate::model::AutomationPlacement,
    ) -> Opening {
        match open(tx, run.id, def_of(tx, run, placement).key(), None).expect("open") {
            Opened::Ready(opening) => *opening,
            Opened::Stopped { missing, .. } => panic!("stopped for {missing:?}"),
            Opened::NoAgent { agent, .. } => panic!("cannot start {agent}"),
            Opened::Carried { .. } | crate::ops::automation_step::Opened::Waiting { .. } | crate::ops::automation_step::Opened::LeftToWait { .. } | crate::ops::automation_step::Opened::LetGo { .. } | crate::ops::automation_step::Opened::Holding { .. } => panic!("not a built-in"),
            Opened::LeftTaskOpen { .. } => panic!("left a task open"),
            Opened::Script(_) => panic!("not a script"),
            Opened::WaitsForRoom { .. } => panic!("not kept out of an action"),
        }
    }

    /// A task of the project, taken by the step that is under way — what a stop has to hand back.
    fn a_task_in_hand(tx: &WriteTx<'_>, project: i64, run_step_id: i64) -> i64 {
        let task = mk_task_in(tx, "見る", Some(project));
        crate::ops::automation_report::take(tx, run_step_id, task).expect("take");
        task
    }

    /// What has been said on a task, in the order it was said.
    fn comments_on(tx: &WriteTx<'_>, task_id: i64) -> Vec<String> {
        read::task_comment_ids(tx.conn(), task_id)
            .expect("ids")
            .into_iter()
            .filter_map(|id| read::task_comment(tx.conn(), id).expect("comment"))
            .map(|c| c.text)
            .collect()
    }

    /// **The task a failed round was filed as** — named on the round, and what the round's task waits
    /// on.
    fn filed_for(tx: &WriteTx<'_>, run_id: i64, task: i64) -> crate::model::Task {
        let round = read::automation_run_task_last(tx.conn(), run_id).expect("read").expect("a round");
        let filed = round.incident_task_id.expect("the round was filed");
        assert!(
            read::dependency_id(tx.conn(), task, filed).expect("read").is_some(),
            "the round's task waits on it",
        );
        read::task(tx.conn(), filed).expect("read").expect("the filed task")
    }

    /// The step execution as it stands now.
    fn step_row(tx: &WriteTx<'_>, run_step_id: i64) -> crate::model::AutomationRunStep {
        read::automation_run_step(tx.conn(), run_step_id).expect("read").expect("the step")
    }

    fn status_of(tx: &WriteTx<'_>, run_id: i64) -> AutomationRunStatus {
        read::automation_run(tx.conn(), run_id).expect("read").expect("the run").status
    }

    #[test]
    fn the_running_index_holds_what_is_not_over_and_the_stops_behind_it() {
        with_tx(|tx| {
            let p = picture(tx, false);
            crate::ops::test_support::room_for_runs(tx, p.automation.id);
            let running = a_run(tx, &p.automation);
            let paused = a_run(tx, &p.automation);
            let stopped = a_run(tx, &p.automation);
            settle(tx, paused.clone(), AutomationPauseKind::EndOfAction).expect("pause");
            ended(tx, stopped.clone(), Ending::Failed(AutomationStoppedReason::Crashed)).expect("fail");
            let live: Vec<i64> = read::automation_runs_live(tx.conn())
                .expect("live")
                .into_iter()
                .map(|one| one.id)
                .collect();
            assert!(live.contains(&running.id) && live.contains(&paused.id) && live.contains(&stopped.id));
            // Under way first and newest first within that, then the failures — which is the order the
            // tab draws, without a screen sorting what it was handed.
            let over = live.iter().position(|id| *id == stopped.id).expect("the failure is on it");
            assert_eq!(over, live.len() - 1, "a failure sits behind everything still going");

            // What is over and needs nobody is not on it: it is the history's.
            ended(tx, running.clone(), Ending::Completed).expect("completed");
            let after = read::automation_runs_live(tx.conn()).expect("live");
            assert!(after.iter().all(|one| one.id != running.id));
            let history = read::automation_runs_history(tx.conn(), None, None, 0, 20).expect("history");
            assert_eq!(history.runs.iter().map(|one| one.id).collect::<Vec<_>>(), vec![running.id]);
        });
    }

    /// What the app ending leaves behind, and what the next launch does with it.
    ///
    /// **Every run that was going is caught, not just the one with a task in hand.** Each was waiting
    /// for a terminal in a window that is gone.
    #[test]
    fn a_launch_stops_every_run_the_last_one_left_standing_and_hands_their_tasks_back() {
        with_tx(|tx| {
            let p = picture(tx, false);
            crate::ops::test_support::room_for_runs(tx, p.automation.id);
            let going = a_run(tx, &p.automation);
            let other = a_run(tx, &p.automation);
            assert_eq!(status_of(tx, going.id), AutomationRunStatus::Running);
            assert_eq!(status_of(tx, other.id), AutomationRunStatus::Running);
            let opening = opened(tx, &going, &p.first);
            let task = a_task_in_hand(tx, p.automation.project_id, opening.run_step.id);
            let assignee = read::task(tx.conn(), task).expect("read").expect("the task").assignee_kind;

            let swept = sweep(tx).expect("sweep");
            assert_eq!(swept.len(), 2, "both were going when the window went");

            for run in [&going, &other] {
                assert_eq!(status_of(tx, run.id), AutomationRunStatus::Failed);
            }
            assert_eq!(
                read::automation_run(tx.conn(), going.id).expect("read").expect("it").stopped_reason,
                Some(AutomationStoppedReason::Crashed),
            );
            // The task the run was holding is back where somebody can pick it up, and it says why.
            assert_eq!(
                read::task(tx.conn(), task).expect("read").expect("the task").status,
                crate::model::TaskStatus::Todo,
            );
            assert!(!comments_on(tx, task).is_empty(), "and it was told what happened");
            // Amenbo cannot tell why it went down, so the round is filed, and the task waits on that
            // rather than being taken straight back to fall the same way. It stays whose it was.
            let filed = filed_for(tx, going.id, task);
            assert_eq!(filed.assignee_kind, Some(ActorKind::Human), "filed to the person");
            assert!(!filed.draft, "filed and finished");
            assert_eq!(
                read::task(tx.conn(), task).expect("read").expect("the task").assignee_kind,
                assignee,
                "the task's own assignee is left alone",
            );
            assert_eq!(
                read::automation_run_task_last(tx.conn(), other.id).expect("read").and_then(|r| r.incident_task_id),
                None,
                "a run with no task in hand files nothing",
            );
        });
    }

    /// **A run's last round goes to the run log when the run ends**, written as the run and the round
    /// stood once both were closed.
    #[test]
    fn the_last_round_is_gathered_for_the_run_log_when_the_run_ends() {
        crate::ops::test_support::with_tx_keeping_runs(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let opening = opened(tx, &run, &p.first);
            assert!(tx.queued_rounds().is_empty());

            let now = read::automation_run(tx.conn(), run.id).expect("read").expect("the run");
            ended(tx, now, Ending::Canceled).expect("cancel");

            let rounds = tx.queued_rounds();
            assert_eq!(rounds.len(), 1);
            assert!(rounds[0].run.ended_at.is_some(), "the run as it ended");
            assert!(rounds[0].round.as_ref().is_some_and(|r| r.ended_at.is_some()), "the round as it was closed");
            assert_eq!(rounds[0].steps.len(), 1);
            assert_eq!(rounds[0].steps[0]["step"]["id"], serde_json::json!(opening.run_step.id));
        });
    }

    // ─────────────── how many runs a role keeps (`automation::let_old_runs_go`) ───────────────

    /// A run of the picture, one round in, ended as `ending`.
    fn over(tx: &WriteTx<'_>, p: &Picture, ending: Ending) -> AutomationRun {
        let run = a_run(tx, &p.automation);
        opened(tx, &run, &p.first);
        let now = read::automation_run(tx.conn(), run.id).expect("read").expect("the run");
        ended(tx, now, ending).expect("end").run
    }

    /// Rewrite one run row as `change` says — what a test reaches for where no op writes it that way.
    fn rewrite(tx: &WriteTx<'_>, run_id: i64, change: impl FnOnce(&mut AutomationRun)) -> AutomationRun {
        let before = read::automation_run(tx.conn(), run_id).expect("read").expect("the run");
        let mut after = before.clone();
        change(&mut after);
        crate::ops::emit_update(tx, record::automation_run(&before), record::automation_run(&after)).expect("rewrite");
        after
    }

    /// Whether the run and every round of it have gone from the store.
    fn gone(tx: &WriteTx<'_>, run_id: i64) -> bool {
        let run = read::automation_run(tx.conn(), run_id).expect("read");
        let rounds = read::automation_run_task_ids(tx.conn(), run_id).expect("rounds");
        if run.is_none() {
            assert!(rounds.is_empty(), "a run's rounds go with it");
        }
        run.is_none()
    }

    /// The runs whose folders the commit will remove.
    fn forgotten(tx: &WriteTx<'_>) -> Vec<i64> {
        tx.forgotten_runs().into_iter().map(|r| r.id).collect()
    }

    /// The feed is far from outrunning anybody.
    const ROOM: i64 = crate::store_engine::CHANGE_FEED_RETAIN / 2;

    /// **The oldest runs past what a role keeps go**, each with its rounds and its folder in the run log,
    /// and the newest stay.
    #[test]
    fn the_oldest_runs_past_what_a_role_keeps_go_with_their_rounds_and_folders() {
        crate::ops::test_support::with_tx_keeping_runs(|tx| {
            let p = picture(tx, false);
            let runs: Vec<AutomationRun> = (0..4).map(|_| over(tx, &p, Ending::Canceled)).collect();
            assert!(runs.iter().all(|r| !read::automation_run_task_ids(tx.conn(), r.id).expect("rounds").is_empty()));
            assert!(tx.forgotten_runs().is_empty(), "a role well within what it keeps lets nothing go");
            let on_step = "1111111111111111111111111111111111111111111111111111111111111111";
            let on_run = "2222222222222222222222222222222222222222222222222222222222222222";
            let on_kept = "3333333333333333333333333333333333333333333333333333333333333333";
            let file = |target, id, hash| {
                crate::ops::attachment::add_blob(tx, target, id, hash, "notes.txt", None, 1, ActorKind::Ai).expect("a file");
            };
            let step_of = |run: &AutomationRun| read::automation_run_step_ids(tx.conn(), run.id).expect("steps")[0];
            file(AttachmentTarget::AutomationRunStep, step_of(&runs[0]), on_step);
            file(AttachmentTarget::AutomationRun, runs[0].id, on_run);
            file(AttachmentTarget::AutomationRunStep, step_of(&runs[2]), on_kept);
            assert!(tx.take_blobs_let_go().is_empty());

            let went = automation::let_old_runs_go_past(tx, &runs[3], 2, ROOM).expect("let go");

            assert_eq!(went, 2);
            assert!(gone(tx, runs[0].id) && gone(tx, runs[1].id));
            assert!(!gone(tx, runs[2].id) && !gone(tx, runs[3].id));
            assert_eq!(forgotten(tx), vec![runs[0].id, runs[1].id], "their folders go once it commits");
            assert_eq!(
                tx.take_blobs_let_go(),
                vec![on_step.to_string(), on_run.to_string()],
                "the blobs of their files are reclaimed once it commits, and the kept run's are not",
            );
        });
    }

    /// **The runs whose role was deleted are counted as one group per automation** — apart from the runs
    /// still in a role.
    #[test]
    fn runs_with_no_role_are_kept_as_a_group_of_their_own() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let role = read::automation_roles_of(tx.conn(), p.automation.id).expect("roles").remove(0).id;
            let in_role: Vec<AutomationRun> = (0..3)
                .map(|_| {
                    let run = over(tx, &p, Ending::Completed);
                    rewrite(tx, run.id, |r| r.role_id = Some(role))
                })
                .collect();
            let no_role: Vec<AutomationRun> = (0..3)
                .map(|_| {
                    let run = over(tx, &p, Ending::Completed);
                    rewrite(tx, run.id, |r| r.role_id = None)
                })
                .collect();

            let went = automation::let_old_runs_go_past(tx, &no_role[2], 2, ROOM).expect("let go");

            assert_eq!(went, 1);
            assert!(gone(tx, no_role[0].id));
            assert!(!gone(tx, no_role[1].id));
            assert!(in_role.iter().all(|r| !gone(tx, r.id)), "the role's own runs are another group");
        });
    }

    /// **A run held back stays past the cap** — one still going, a failure nobody has seen, and one whose
    /// filed task, on the run or on a round, is still open — and goes once nothing holds it back.
    #[test]
    fn a_run_held_back_stays_until_nothing_holds_it() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let unseen = over(tx, &p, Ending::Failed(AutomationStoppedReason::Crashed));
            let filed_on_run = over(tx, &p, Ending::Canceled);
            let on_run = mk_task_in(tx, "Alice の失敗", Some(p.project));
            rewrite(tx, filed_on_run.id, |r| r.incident_task_id = Some(on_run));
            let filed_on_round = over(tx, &p, Ending::Canceled);
            let on_round = mk_task_in(tx, "Bob の失敗", Some(p.project));
            let round = read::automation_run_task_last(tx.conn(), filed_on_round.id).expect("read").expect("a round");
            let mut named = round.clone();
            named.incident_task_id = Some(on_round);
            crate::ops::emit_update(tx, record::automation_run_task(&round), record::automation_run_task(&named))
                .expect("file the round");
            let going = a_run(tx, &p.automation);

            assert_eq!(automation::let_old_runs_go_past(tx, &going, 0, ROOM).expect("let go"), 0);

            acknowledge(tx, unseen.id, ActorKind::Human).expect("seen");
            assert_eq!(automation::let_old_runs_go_past(tx, &going, 0, ROOM).expect("let go"), 1);
            assert!(gone(tx, unseen.id), "seen, the failure goes");
            assert!(!gone(tx, filed_on_run.id) && !gone(tx, filed_on_round.id));

            for task in [on_run, on_round] {
                crate::ops::task::set_status(tx, task, TaskStatus::Done, ActorKind::Human).expect("close the filed task");
            }
            assert_eq!(automation::let_old_runs_go_past(tx, &going, 0, ROOM).expect("let go"), 2);
            assert!(gone(tx, filed_on_run.id) && gone(tx, filed_on_round.id));
            assert!(!gone(tx, going.id), "a run still going never goes");
        });
    }

    /// Whether the launch and how many were in each role for it have gone from the store.
    fn launch_gone(tx: &WriteTx<'_>, launch_id: i64) -> bool {
        let launch = read::automation_launch(tx.conn(), launch_id).expect("read");
        if launch.is_none() {
            assert!(
                read::automation_launch_roles(tx.conn(), launch_id).expect("roles").is_empty(),
                "a launch's roles go with it"
            );
        }
        launch.is_none()
    }

    /// **An ended launch goes with its last run**, its roles with it — and stays while a run of it is left.
    #[test]
    fn an_ended_launch_goes_with_its_last_run() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let runs: Vec<AutomationRun> = (0..2).map(|_| over(tx, &p, Ending::Canceled)).collect();
            let ended_one = runs[0].launch_id.expect("launched");
            assert_eq!(runs[1].launch_id, Some(ended_one), "both in one launch");
            assert!(!read::automation_launch_roles(tx.conn(), ended_one).expect("roles").is_empty());
            stop_launch(tx, ended_one).expect("stop the launch");
            let going = a_run(tx, &p.automation);
            assert_ne!(going.launch_id, Some(ended_one), "a fresh launch");

            assert_eq!(automation::let_old_runs_go_past(tx, &going, 2, ROOM).expect("let go"), 1);
            assert!(gone(tx, runs[0].id) && !gone(tx, runs[1].id));
            assert!(!launch_gone(tx, ended_one), "a run of it is left");

            assert_eq!(automation::let_old_runs_go_past(tx, &going, 1, ROOM).expect("let go"), 1);
            assert!(gone(tx, runs[1].id));
            assert!(launch_gone(tx, ended_one), "its last run went, and it with it");
            assert!(!launch_gone(tx, going.launch_id.expect("launched")), "the launch still going stays");
        });
    }

    fn hourly(title: &str) -> automation::NewTrigger {
        automation::NewTrigger {
            name: String::new(),
            role_id: None,
            when: crate::model::TriggerWhen::Every { minutes: 60 },
            condition: None,
            script: None,
            task: automation::NewTriggerTask::Fixed {
                title: title.into(),
                notes: String::new(),
                data: String::new(),
                files: Vec::new(),
                key: String::new(),
            },
            values: Vec::new(),
            priority: None,
            at_binding_id: None,
        }
    }

    /// **Stopping a launch with its triggers switches off those of its automation that are on**, in the
    /// same write: one already off is left out, and those of another automation are left alone. Read
    /// before the stop, they are what is counted.
    #[test]
    fn a_launch_stopped_with_its_triggers_switches_them_off() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let first = automation::trigger_add(tx, p.automation.id, hourly("受信箱を見る")).expect("the first");
            let second = automation::trigger_add(tx, p.automation.id, hourly("点検する")).expect("the second");
            let off = automation::trigger_add(tx, p.automation.id, hourly("止めてある")).expect("the third");
            automation::trigger_set_enabled(tx, off.id, false).expect("switch it off");
            let elsewhere = automation::add(tx, p.project, NewAutomation { name: "よそ".into(), ..Default::default() })
                .expect("another automation");
            let other = automation::trigger_add(tx, elsewhere.id, hourly("よそを見る")).expect("another's");
            let run = a_run(tx, &p.automation);
            let launch = run.launch_id.expect("launched");

            let leading: Vec<i64> = crate::ops::automation_run::launch_triggers(tx.conn(), launch)
                .expect("read")
                .iter()
                .map(|t| t.id)
                .collect();
            assert_eq!(leading, vec![first.id, second.id], "the two that are on");

            let acted = stop_launch_and_its_triggers(tx, launch).expect("stop");
            assert_eq!(acted.launch.status, AutomationLaunchStatus::Ended);
            assert_eq!(status_of(tx, run.id), AutomationRunStatus::Canceled);
            let switched: Vec<i64> = acted.triggers_off.iter().map(|t| t.id).collect();
            assert_eq!(switched, vec![first.id, second.id]);
            for id in [first.id, second.id, off.id] {
                assert!(!read::automation_trigger(tx.conn(), id).expect("read").expect("it").enabled);
            }
            assert!(read::automation_trigger(tx.conn(), other.id).expect("read").expect("it").enabled, "left alone");
            assert!(
                crate::ops::automation_run::launch_triggers(tx.conn(), launch).expect("read").is_empty(),
                "none is left to open a fresh launch",
            );
        });
    }

    /// **A launch stopped without its triggers leaves them on**, and one that cannot be stopped switches
    /// none off.
    #[test]
    fn a_launch_stopped_alone_leaves_its_triggers_on() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let trigger = automation::trigger_add(tx, p.automation.id, hourly("受信箱を見る")).expect("a trigger");
            let launch = a_run(tx, &p.automation).launch_id.expect("launched");

            let acted = stop_launch(tx, launch).expect("stop");
            assert!(acted.triggers_off.is_empty());
            assert!(read::automation_trigger(tx.conn(), trigger.id).expect("read").expect("it").enabled);
            assert_eq!(crate::ops::automation_run::launch_triggers(tx.conn(), launch).expect("read").len(), 1);

            let refused = stop_launch_and_its_triggers(tx, launch);
            assert!(matches!(refused, Err(Error::Invalid(_))), "it has ended already");
            assert!(read::automation_trigger(tx.conn(), trigger.id).expect("read").expect("it").enabled);
            assert!(matches!(
                crate::ops::automation_run::launch_triggers(tx.conn(), launch + 1000),
                Err(Error::NotFound(_)),
            ));
        });
    }

    /// **A launch running or paused stays with no run left**, and goes once a person has ended it — the
    /// let-go after the next run ends picks it up.
    #[test]
    fn a_launch_with_no_run_left_goes_only_once_it_has_ended() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let old = over(tx, &p, Ending::Canceled);
            let launch = old.launch_id.expect("launched");
            // The run that asks stays whatever happens, so it is put outside the launch.
            let asking = over(tx, &p, Ending::Canceled);
            let asking = rewrite(tx, asking.id, |r| r.launch_id = None);

            assert_eq!(automation::let_old_runs_go_past(tx, &asking, 0, ROOM).expect("let go"), 1);
            assert!(gone(tx, old.id));
            assert!(!launch_gone(tx, launch), "running, it stays");

            pause_launch(tx, launch).expect("pause");
            assert_eq!(automation::let_old_runs_go_past(tx, &asking, 0, ROOM).expect("let go"), 0);
            assert!(!launch_gone(tx, launch), "paused, it stays");

            stop_launch(tx, launch).expect("stop");
            assert_eq!(automation::let_old_runs_go_past(tx, &asking, 0, ROOM).expect("let go"), 0);
            assert!(launch_gone(tx, launch), "ended with no run, it goes");
        });
    }

    /// **The launch waits for room in the feed, as the runs do** — one whose last run took the room goes
    /// the next time.
    #[test]
    fn letting_a_launch_go_stops_before_the_feed_outruns_a_reader_it_waits_for() {
        with_tx_on_a_store_of(12_000, |tx| {
            let p = picture(tx, false);
            let old = over(tx, &p, Ending::Canceled);
            let ended_one = old.launch_id.expect("launched");
            stop_launch(tx, ended_one).expect("stop the launch");
            let going = a_run(tx, &p.automation);
            let head = feed_on(tx, 9_000);
            let edge = edge(tx, head);

            reader_at(tx, "viewer", head + tx.feed_rows_pending() + 1 - edge, true);
            assert_eq!(automation::let_old_runs_go_past(tx, &going, 0, ROOM).expect("let go"), 1);
            assert!(gone(tx, old.id));
            assert!(!launch_gone(tx, ended_one), "the run took the room");

            reader_at(tx, "viewer", head, true);
            assert_eq!(automation::let_old_runs_go_past(tx, &going, 0, ROOM).expect("let go"), 0);
            assert!(launch_gone(tx, ended_one), "it went the next time");
        });
    }

    /// [`with_tx`], on a store already holding `tasks` tasks — written before the transaction opens, so
    /// they count in what re-reading the whole store hands a reader and not in what this write adds to
    /// the feed.
    fn with_tx_on_a_store_of(tasks: i64, f: impl FnOnce(&WriteTx<'_>)) {
        let engine = crate::ops::test_support::new_engine();
        engine
            .conn()
            .execute(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1) \
                 INSERT INTO task (id, title) SELECT 1000000 + i, 'task' FROM n",
                [tasks],
            )
            .expect("a store of many tasks");
        let tx = engine.write().expect("write transaction");
        f(&tx);
    }

    /// Append `rows` records to the change feed, as earlier writes would have; answers the feed's head.
    fn feed_on(tx: &WriteTx<'_>, rows: i64) -> i64 {
        tx.conn()
            .execute(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1) \
                 INSERT INTO change_feed (dataset, row_id, op) SELECT 'task', i, 'update' FROM n",
                [rows],
            )
            .expect("the feed runs on");
        read::change_feed_head(tx.conn()).expect("head")
    }

    /// Write one reader's line among the feed's readers.
    fn reader_at(tx: &WriteTx<'_>, name: &str, cursor: i64, reading: bool) {
        tx.conn()
            .execute(
                "INSERT INTO feed_reader (name, cursor, reading) VALUES (?1, ?2, ?3) \
                 ON CONFLICT (name) DO UPDATE SET cursor = excluded.cursor, reading = excluded.reading",
                rusqlite::params![name, cursor, i64::from(reading)],
            )
            .expect("where the reader read up to");
    }

    /// How far the feed may run past a reader it waits for: [`ROOM`], or half of what re-reading the whole
    /// store would hand it if that is more.
    fn edge(tx: &WriteTx<'_>, head: i64) -> i64 {
        reader_at(tx, "measure", head, true);
        let reader = crate::store_engine::reader_waited_for(tx.conn(), head, i64::MAX)
            .expect("read the readers")
            .expect("a reader at the head is waited for");
        tx.conn().execute("DELETE FROM feed_reader WHERE name = 'measure'", []).expect("forget it");
        ROOM.max(reader.whole / 2)
    }

    /// **It stops before the feed outruns a reader it waits for** — one that is reading, further behind
    /// than the window [`crate::store_engine::CHANGE_FEED_RETAIN`] keeps, and still waited for since
    /// re-reading the whole store would hand it more — and what is left goes the next time, once the
    /// reader has read on.
    #[test]
    fn letting_runs_go_stops_before_the_feed_outruns_a_reader_it_waits_for() {
        with_tx_on_a_store_of(12_000, |tx| {
            let p = picture(tx, false);
            let runs: Vec<AutomationRun> = (0..3).map(|_| over(tx, &p, Ending::Canceled)).collect();
            let head = feed_on(tx, 9_000);
            let edge = edge(tx, head);
            assert!(edge > crate::store_engine::CHANGE_FEED_RETAIN, "the reader is waited for past the window");

            reader_at(tx, "viewer", head + tx.feed_rows_pending() - edge - 1, true);
            assert_eq!(automation::let_old_runs_go_past(tx, &runs[2], 0, ROOM).expect("let go"), 0);

            // Right at the edge, the row this write may add to the feed counted in: one run fits, and the
            // rows it takes put the feed past the edge.
            reader_at(tx, "viewer", head + tx.feed_rows_pending() + 1 - edge, true);
            assert_eq!(automation::let_old_runs_go_past(tx, &runs[2], 0, ROOM).expect("let go"), 1);
            assert!(gone(tx, runs[0].id) && !gone(tx, runs[1].id), "one run, and then it stopped");

            reader_at(tx, "viewer", head, true);
            assert_eq!(automation::let_old_runs_go_past(tx, &runs[2], 0, ROOM).expect("let go"), 1);
            assert!(gone(tx, runs[1].id), "the rest went the next time");
        });
    }

    /// **A reader switched off is not waited for**: it reads the whole store again anyway, so only this
    /// operation's own rows are held to [`ROOM`].
    #[test]
    fn letting_runs_go_does_not_wait_for_a_reader_switched_off() {
        with_tx_on_a_store_of(12_000, |tx| {
            let p = picture(tx, false);
            let runs: Vec<AutomationRun> = (0..3).map(|_| over(tx, &p, Ending::Canceled)).collect();
            let head = feed_on(tx, 9_000);
            let edge = edge(tx, head);

            reader_at(tx, "viewer", head + tx.feed_rows_pending() - edge - 1, true);
            assert_eq!(automation::let_old_runs_go_past(tx, &runs[2], 0, ROOM).expect("let go"), 0, "reading, it holds");

            reader_at(tx, "viewer", head + tx.feed_rows_pending() - edge - 1, false);
            assert_eq!(automation::let_old_runs_go_past(tx, &runs[2], 0, ROOM).expect("let go"), 2);
        });
    }

    /// **A reader further behind than re-reading the whole store would take is not waited for**: the
    /// re-read is the cheaper road for it, so only this operation's own rows are held to [`ROOM`].
    #[test]
    fn letting_runs_go_does_not_wait_for_a_reader_further_behind_than_the_whole_store() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let runs: Vec<AutomationRun> = (0..3).map(|_| over(tx, &p, Ending::Canceled)).collect();
            let head = feed_on(tx, 4_000);
            reader_at(tx, "viewer", 1, true);
            assert_eq!(
                crate::store_engine::reader_waited_for(tx.conn(), head, i64::MAX).expect("read the readers"),
                None,
                "a small store: the reader 4,000 records behind would rather read it whole"
            );

            assert_eq!(automation::let_old_runs_go_past(tx, &runs[2], 0, ROOM).expect("let go"), 2);
        });
    }

    /// **With several readers, it stops before the feed outruns the one furthest behind** that it waits
    /// for — one switched off further back holds nothing.
    #[test]
    fn letting_runs_go_stops_at_the_reader_furthest_behind() {
        with_tx_on_a_store_of(12_000, |tx| {
            let p = picture(tx, false);
            let runs: Vec<AutomationRun> = (0..3).map(|_| over(tx, &p, Ending::Canceled)).collect();
            let head = feed_on(tx, 9_000);
            let edge = edge(tx, head);
            reader_at(tx, "viewer", head, true);
            reader_at(tx, "away", 1, false);

            reader_at(tx, "other", head + tx.feed_rows_pending() - edge - 1, true);
            assert_eq!(automation::let_old_runs_go_past(tx, &runs[2], 0, ROOM).expect("let go"), 0);

            reader_at(tx, "other", head, true);
            assert_eq!(automation::let_old_runs_go_past(tx, &runs[2], 0, ROOM).expect("let go"), 2);
        });
    }

    /// **Deleting an archived automation takes each run's folder in the run log with it.**
    #[test]
    fn deleting_an_archived_automation_takes_its_runs_folders() {
        crate::ops::test_support::with_tx_keeping_runs(|tx| {
            let p = picture(tx, false);
            let runs = [over(tx, &p, Ending::Completed), over(tx, &p, Ending::Canceled)];
            for launch in runs.iter().filter_map(|r| r.launch_id).collect::<std::collections::BTreeSet<_>>() {
                stop_launch(tx, launch).expect("stop the launch");
            }
            automation::update(tx, p.automation.id, None, None, Some(true), None, None).expect("archive");
            automation::delete(tx, p.automation.id).expect("delete the automation");
            assert_eq!(forgotten(tx), vec![runs[0].id, runs[1].id]);
        });
    }

    /// **Deleting a project takes each run's folder in the run log with it.**
    #[test]
    fn deleting_a_project_takes_its_runs_folders() {
        crate::ops::test_support::with_tx_keeping_runs(|tx| {
            let p = picture(tx, false);
            let run = over(tx, &p, Ending::Completed);
            crate::ops::project::delete(tx, p.project, ActorKind::Human).expect("delete the project");
            assert_eq!(forgotten(tx), vec![run.id]);
        });
    }

    /// **A deleted run's folder goes once the deletion commits**, and stays where it rolls back.
    #[test]
    fn a_deleted_runs_folder_goes_once_the_deletion_commits() {
        let base = std::env::temp_dir().join(format!("amenbo-forget-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let place = crate::run_log::Place { runs: base.join("runs"), blobs: base.join("blobs") };
        let mut engine = crate::ops::test_support::new_engine();
        engine.keep_run_logs_in(place.clone());
        engine.keep_activity_in(base.join("activity.jsonl"));
        let run = {
            let tx = engine.write().expect("write");
            let p = picture(&tx, false);
            let run = over(&tx, &p, Ending::Completed);
            tx.commit().expect("commit");
            run
        };
        let dir = crate::run_log::dir_of(&place.runs, &run);
        assert!(dir.join(crate::run_log::round_file_name(1)).exists(), "its round was written");

        {
            let tx = engine.write().expect("write");
            automation::run_delete(&tx, run.id).expect("delete");
        }
        assert!(dir.exists(), "a deletion rolled back leaves the folder");

        let tx = engine.write().expect("write");
        automation::run_delete(&tx, run.id).expect("delete");
        tx.commit().expect("commit");
        assert!(!dir.exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    // ─────────── the detail of finished runs (`automation::let_finished_rounds_go`) ───────────

    /// An engine whose run log is a real folder of its own, cleared before `f` and after it.
    fn on_a_run_log(name: &str, f: impl FnOnce(&crate::store_engine::StoreEngine, &crate::run_log::Place)) {
        let base = std::env::temp_dir().join(format!("amenbo-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let place = crate::run_log::Place { runs: base.join("runs"), blobs: base.join("blobs") };
        let mut engine = crate::ops::test_support::new_engine();
        engine.keep_run_logs_in(place.clone());
        engine.keep_activity_in(base.join("activity.jsonl"));
        f(&engine, &place);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The step executions of a run still in the store.
    fn steps_left(tx: &WriteTx<'_>, run_id: i64) -> Vec<i64> {
        read::automation_run_steps_of(tx.conn(), run_id).expect("steps").into_iter().map(|s| s.id).collect()
    }

    /// **A finished run lets its last round's detail go the next time a run of its role ends** — once
    /// its file is written, not in the transaction that ends it. Its step executions go with their
    /// values; the run row and its round rows stay. The run reads back from the run log, with the step
    /// each execution ran.
    #[test]
    fn a_finished_runs_last_round_lets_its_detail_go_once_the_run_log_holds_it() {
        on_a_run_log("finished-let-go", |engine, place| {
            let (p, first) = {
                let tx = engine.write().expect("write");
                let p = picture(&tx, false);
                let first = over(&tx, &p, Ending::Completed);
                assert_eq!(steps_left(&tx, first.id).len(), 1, "its last round has no file yet, so it stays");
                tx.commit().expect("commit");
                (p, first)
            };
            let dir = crate::run_log::dir_of(&place.runs, &first);
            assert!(dir.join(crate::run_log::round_file_name(1)).exists(), "its round was written");
            let step = {
                let tx = engine.write().expect("write");
                steps_left(&tx, first.id)[0]
            };

            let tx = engine.write().expect("write");
            let blob = "deadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef";
            crate::ops::attachment::add_blob(&tx, AttachmentTarget::AutomationRunStep, step, blob, "notes.txt", None, 1, ActorKind::Ai)
                .expect("a file on its last round");
            let used = read::automation_run_step(tx.conn(), step).expect("read").expect("the step").def_key();
            let second = over(&tx, &p, Ending::Completed);

            assert!(steps_left(&tx, first.id).is_empty(), "the round the run log holds lets its detail go");
            assert_eq!(tx.take_blobs_let_go(), vec![blob.to_string()], "its blob is reclaimed once this commits");
            assert!(read::automation_run_values_of(tx.conn(), step).expect("values").is_empty());
            assert!(read::automation_run(tx.conn(), first.id).expect("read").is_some(), "the run row stays");
            assert_eq!(read::automation_run_task_ids(tx.conn(), first.id).expect("rounds").len(), 1, "its round row stays");
            assert_eq!(steps_left(&tx, second.id).len(), 1, "the run just ended keeps its last round");
            for table in ["automation_run_value", "automation_run_step"] {
                let mut check = tx.conn().prepare(&format!("PRAGMA foreign_key_check({table})")).expect("check the references");
                assert_eq!(check.query_map([], |_| Ok(())).expect("check").count(), 0, "no row names one that went");
            }

            let detail = crate::run_log::detail(tx.conn(), Some(&place.runs), first.id).expect("read").expect("the run");
            assert_eq!(detail.steps.iter().map(|s| s.step.id).collect::<Vec<_>>(), vec![step], "read back from the run log");
            assert!(detail.defs.iter().any(|d| d.key() == used), "with the step it ran");
            assert!(
                dir.join("defs").read_dir().expect("the steps' folder").count() > 0,
                "the step it ran is written beside its round",
            );
        });
    }

    /// **A failure nobody has seen keeps its detail** (`AMB-D-989`), and lets it go once it is seen.
    #[test]
    fn a_failure_keeps_its_detail_until_somebody_has_seen_it() {
        on_a_run_log("finished-unseen", |engine, _| {
            let (p, failed) = {
                let tx = engine.write().expect("write");
                let p = picture(&tx, false);
                let failed = over(&tx, &p, Ending::Failed(AutomationStoppedReason::Crashed));
                tx.commit().expect("commit");
                (p, failed)
            };
            let tx = engine.write().expect("write");
            let next = over(&tx, &p, Ending::Canceled);
            assert_eq!(steps_left(&tx, failed.id).len(), 1, "unseen, it keeps its last step");

            acknowledge(&tx, failed.id, ActorKind::Human).expect("seen");
            assert_eq!(automation::let_finished_rounds_go_past(&tx, &next, ROOM).expect("let go"), 1);
            assert!(steps_left(&tx, failed.id).is_empty(), "seen, it lets its detail go");
        });
    }

    /// **It stops before the feed is past the room**, between one round and the next, and what is left
    /// goes the next time.
    #[test]
    fn letting_finished_rounds_go_stops_at_the_room() {
        on_a_run_log("finished-room", |engine, _| {
            let runs = {
                let tx = engine.write().expect("write");
                let p = picture(&tx, false);
                let runs: Vec<AutomationRun> = (0..2).map(|_| over(&tx, &p, Ending::Canceled)).collect();
                tx.commit().expect("commit");
                runs
            };
            let tx = engine.write().expect("write");
            assert_eq!(automation::let_finished_rounds_go_past(&tx, &runs[1], 0).expect("let go"), 1, "one round, and then it stopped");
            assert!(steps_left(&tx, runs[0].id).is_empty() && !steps_left(&tx, runs[1].id).is_empty());
            assert_eq!(automation::let_finished_rounds_go_past(&tx, &runs[1], ROOM).expect("let go"), 1);
            assert!(steps_left(&tx, runs[1].id).is_empty(), "the rest went the next time");
        });
    }

    /// **A run that ends lets the detail of other automations' finished runs go too** — what a role whose
    /// runs no longer end, and the store from before the run log, would otherwise keep for good. A round
    /// whose file is not there keeps its detail, and so does a run still under way.
    #[test]
    fn a_run_ending_lets_other_automations_finished_rounds_go() {
        on_a_run_log("finished-elsewhere", |engine, place| {
            let (mine, done, unwritten, going) = {
                let tx = engine.write().expect("write");
                let mine = picture(&tx, false);
                let theirs = picture(&tx, false);
                crate::ops::test_support::room_for_runs(&tx, theirs.automation.id);
                let done = over(&tx, &theirs, Ending::Completed);
                let unwritten = over(&tx, &theirs, Ending::Canceled);
                let going = a_run(&tx, &theirs.automation);
                opened(&tx, &going, &theirs.first);
                tx.commit().expect("commit");
                (mine, done, unwritten, going)
            };
            let file = crate::run_log::dir_of(&place.runs, &unwritten).join(crate::run_log::round_file_name(1));
            std::fs::remove_file(file).expect("lose the round's file");

            let tx = engine.write().expect("write");
            over(&tx, &mine, Ending::Completed);
            assert!(steps_left(&tx, done.id).is_empty(), "another automation's finished round lets its detail go");
            assert_eq!(steps_left(&tx, unwritten.id).len(), 1, "a round whose file is not there keeps it");
            assert_eq!(steps_left(&tx, going.id).len(), 1, "a run under way keeps it");
        });
    }

    /// A run of the picture that walked one step no round holds — the shape of a run of a role started
    /// by a trigger, which takes no task — ended as `ending`. Answers the run and that step.
    fn loose_over(tx: &WriteTx<'_>, p: &Picture, ending: Ending) -> (AutomationRun, crate::model::AutomationRunStep) {
        let run = a_run(tx, &p.automation);
        let opening = opened(tx, &run, &p.second);
        assert_eq!(opening.run_step.run_task_id, None, "no round holds it");
        let now = read::automation_run(tx.conn(), run.id).expect("read").expect("the run");
        (ended(tx, now, ending).expect("end").run, opening.run_step)
    }

    /// **The steps no round holds go to the run log when the run ends** — into `loose.jsonl` beside the
    /// steps they ran — and stay in the store until the next run ends.
    #[test]
    fn the_steps_no_round_holds_are_written_when_the_run_ends() {
        on_a_run_log("loose-written", |engine, place| {
            let tx = engine.write().expect("write");
            let p = picture(&tx, false);
            let (run, step) = loose_over(&tx, &p, Ending::Completed);
            let queued = tx.queued_rounds();
            assert_eq!(queued.len(), 1, "gathered once, though the let-go saw it too");
            assert!(queued[0].round.is_none());
            assert_eq!(queued[0].steps[0]["step"]["id"], serde_json::json!(step.id));
            assert_eq!(steps_left(&tx, run.id), vec![step.id], "its file is not there yet, so it stays");
            tx.commit().expect("commit");

            let dir = crate::run_log::dir_of(&place.runs, &run);
            assert!(dir.join(crate::run_log::LOOSE_FILE_NAME).exists(), "its steps were written");
            assert!(
                dir.join("defs").read_dir().expect("the steps' folder").count() > 0,
                "the step it ran is written beside them",
            );
        });
    }

    /// **The steps no round holds let their detail go the next time a run ends**, once their file is
    /// there, and the run reads back the same from the run log, with the step each execution ran.
    #[test]
    fn the_steps_no_round_holds_go_once_the_run_log_holds_them() {
        on_a_run_log("loose-let-go", |engine, place| {
            let (p, first, step) = {
                let tx = engine.write().expect("write");
                let p = picture(&tx, false);
                let (first, step) = loose_over(&tx, &p, Ending::Completed);
                tx.commit().expect("commit");
                (p, first, step)
            };

            let tx = engine.write().expect("write");
            let (second, _) = loose_over(&tx, &p, Ending::Completed);

            assert!(steps_left(&tx, first.id).is_empty(), "the steps the run log holds let their detail go");
            assert!(read::automation_run(tx.conn(), first.id).expect("read").is_some(), "the run row stays");
            assert_eq!(steps_left(&tx, second.id).len(), 1, "the run just ended keeps its steps");
            let detail = crate::run_log::detail(tx.conn(), Some(&place.runs), first.id).expect("read").expect("the run");
            assert_eq!(detail.steps.iter().map(|s| s.step.id).collect::<Vec<_>>(), vec![step.id], "read back from the run log");
            assert_eq!(detail.steps[0].step.report, step.report);
            assert!(detail.defs.iter().any(|d| d.key() == step.def_key()), "with the step it ran");
        });
    }

    /// **A failure nobody has seen keeps the steps no round holds** (`AMB-D-989`), though they are
    /// written as it ends, and lets them go once it is seen.
    #[test]
    fn a_failure_keeps_the_steps_no_round_holds_until_somebody_has_seen_it() {
        on_a_run_log("loose-unseen", |engine, place| {
            let (p, failed) = {
                let tx = engine.write().expect("write");
                let p = picture(&tx, false);
                let (failed, _) = loose_over(&tx, &p, Ending::Failed(AutomationStoppedReason::Crashed));
                tx.commit().expect("commit");
                (p, failed)
            };
            let file = crate::run_log::dir_of(&place.runs, &failed).join(crate::run_log::LOOSE_FILE_NAME);
            assert!(file.exists(), "written as it ended");

            let tx = engine.write().expect("write");
            let (next, _) = loose_over(&tx, &p, Ending::Canceled);
            assert_eq!(steps_left(&tx, failed.id).len(), 1, "unseen, it keeps its steps");

            acknowledge(&tx, failed.id, ActorKind::Human).expect("seen");
            automation::let_finished_rounds_go_past(&tx, &next, ROOM).expect("let go");
            assert!(steps_left(&tx, failed.id).is_empty(), "seen, it lets them go");
        });
    }

    /// **Steps no round holds with no file stay**, and are gathered for one where the let-go finds them
    /// — a run that ended before the file was kept, or whose file was lost — to go the time after.
    #[test]
    fn the_steps_no_round_holds_with_no_file_are_written_then_go() {
        on_a_run_log("loose-unwritten", |engine, place| {
            let (p, first) = {
                let tx = engine.write().expect("write");
                let p = picture(&tx, false);
                let (first, _) = loose_over(&tx, &p, Ending::Completed);
                tx.commit().expect("commit");
                (p, first)
            };
            let dir = crate::run_log::dir_of(&place.runs, &first);
            std::fs::remove_dir_all(&dir).expect("lose the run's folder");

            {
                let tx = engine.write().expect("write");
                loose_over(&tx, &p, Ending::Completed);
                assert_eq!(steps_left(&tx, first.id).len(), 1, "with no file, its steps stay");
                assert!(
                    tx.queued_rounds().iter().any(|r| r.round.is_none() && r.run.id == first.id),
                    "and are gathered for the run log",
                );
                tx.commit().expect("commit");
            }
            assert!(dir.join(crate::run_log::LOOSE_FILE_NAME).exists(), "written again");

            let tx = engine.write().expect("write");
            loose_over(&tx, &p, Ending::Completed);
            assert!(steps_left(&tx, first.id).is_empty(), "and go the time after");
        });
    }

    /// **The runs of the role that ended go first**, then the others', and it stops at the room
    /// wherever it is: what is left goes the next time.
    #[test]
    fn letting_finished_rounds_go_takes_its_own_role_first_and_stops_at_the_room() {
        on_a_run_log("finished-own-first", |engine, _| {
            let (theirs, mine) = {
                let tx = engine.write().expect("write");
                let other = picture(&tx, false);
                let p = picture(&tx, false);
                let theirs = over(&tx, &other, Ending::Completed);
                let mine: Vec<AutomationRun> = (0..2).map(|_| over(&tx, &p, Ending::Completed)).collect();
                tx.commit().expect("commit");
                (theirs, mine)
            };
            let tx = engine.write().expect("write");
            assert_eq!(automation::let_finished_rounds_go_past(&tx, &mine[1], 0).expect("let go"), 1, "one round, and then it stopped");
            assert!(steps_left(&tx, mine[0].id).is_empty(), "its own role's oldest run went first");
            assert_eq!(steps_left(&tx, theirs.id).len(), 1, "the older run of another automation waits");
            assert_eq!(automation::let_finished_rounds_go_past(&tx, &mine[1], ROOM).expect("let go"), 2);
            assert!(steps_left(&tx, mine[1].id).is_empty() && steps_left(&tx, theirs.id).is_empty(), "the rest went the next time");
        });
    }

    /// **An engine with no run log lets no finished run's detail go**, of its own role or any other.
    #[test]
    fn with_no_run_log_a_finished_run_keeps_its_detail() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let other = picture(tx, false);
            let theirs = over(tx, &other, Ending::Completed);
            let runs: Vec<AutomationRun> = (0..2).map(|_| over(tx, &p, Ending::Completed)).collect();
            assert_eq!(automation::let_finished_rounds_go_past(tx, &runs[1], ROOM).expect("let go"), 0);
            assert_eq!(steps_left(tx, runs[0].id).len(), 1);
            assert_eq!(steps_left(tx, theirs.id).len(), 1);
        });
    }

    /// A run that ends before any round began has nothing to write.
    #[test]
    fn a_run_with_no_round_gathers_nothing_for_the_run_log() {
        crate::ops::test_support::with_tx_keeping_runs(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            ended(tx, run, Ending::Failed(AutomationStoppedReason::Crashed)).expect("fail");
            assert!(tx.queued_rounds().is_empty());
        });
    }

    /// **A failed round names the seat it failed in**, read as it failed: its run's place among the runs
    /// under way then. A run that left its seat a moment before — in the same second — is not counted,
    /// and a round that filed nothing names no seat.
    #[test]
    fn a_failed_round_names_the_seat_it_failed_in() {
        with_tx(|tx| {
            let p = picture(tx, false);
            crate::ops::test_support::room_for_runs(tx, p.automation.id);
            let first = a_run(tx, &p.automation);
            let second = a_run(tx, &p.automation);
            let third = a_run(tx, &p.automation);
            let seat_of = |run: &AutomationRun| {
                read::automation_run_task_last(tx.conn(), run.id).expect("read").and_then(|r| r.seat)
            };
            let fail = |run: &AutomationRun| {
                let opening = opened(tx, run, &p.first);
                let task = a_task_in_hand(tx, p.project, opening.run_step.id);
                let now = read::automation_run(tx.conn(), run.id).expect("read").expect("the run");
                ended(tx, now, Ending::Failed(AutomationStoppedReason::Crashed)).expect("fail");
                filed_for(tx, run.id, task);
            };

            ended(tx, first.clone(), Ending::Failed(AutomationStoppedReason::Crashed)).expect("fail");
            assert_eq!(seat_of(&first), None, "a round that filed nothing names no seat");
            fail(&third);
            assert_eq!(seat_of(&third), Some(2), "the run that left a moment before is not counted");
            fail(&second);
            assert_eq!(seat_of(&second), Some(1));
        });
    }

    #[test]
    fn pausing_a_running_run_waits_for_the_action_under_way() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            a_task_in_hand(tx, p.project, step.run_step.id);

            let asked = pause(tx, run.id).expect("pause");
            assert!(matches!(asked, Paused::Asked(_)), "an action is under way");
            assert_eq!(status_of(tx, run.id), AutomationRunStatus::Running, "not cut in half");

            let next = done(tx, step.run_step.id, None, "Looked at it.").expect("done");
            assert!(matches!(next, Next::Paused(_)), "the pause is answered at the end of the action");
            assert_eq!(status_of(tx, run.id), AutomationRunStatus::Paused);
            assert!(
                read::automation_run_ids_running(tx.conn()).expect("running").is_empty(),
                "and it is no longer one of the runs that are going",
            );
        });
    }

    #[test]
    fn a_paused_run_keeps_the_task_it_was_working() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            let task = a_task_in_hand(tx, p.project, step.run_step.id);
            pause(tx, run.id).expect("pause");
            done(tx, step.run_step.id, None, "Looked at it.").expect("done");
            assert_eq!(
                read::task_status(tx.conn(), task).expect("read"),
                Some(TaskStatus::InProgress),
                "the work is half done and nobody else should take it",
            );
        });
    }

    #[test]
    fn resuming_opens_the_step_after_the_one_it_paused_on() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            a_task_in_hand(tx, p.project, step.run_step.id);
            pause(tx, run.id).expect("pause");
            done(tx, step.run_step.id, None, "Looked at it.").expect("done");
            let paused = read::automation_run(tx.conn(), run.id).expect("read").expect("the run");
            assert_eq!(
                paused.pause_kind,
                Some(AutomationPauseKind::EndOfAction),
                "it stopped at the end of the action",
            );

            let Resumed { run: after, next } =
                resume(tx, run.id, None, crate::ops::automation_run::nothing_asked(), None).expect("resume");
            assert_eq!(after.status, AutomationRunStatus::Running);
            assert_eq!(after.pause_kind, None, "a running run is stopped at neither");
            assert_eq!(next.step_id, Some(p.second.id), "it goes on where it left off");
        });
    }

    /// **Picked up after pausing at the end of an action, a run goes on from the version it launched
    /// on, not from the automation rewritten since** (`AMB-D-1015`): it is pointed at no newer version,
    /// and the step it opens next is the one written before.
    #[test]
    fn resuming_after_the_end_of_an_action_keeps_the_version_it_has() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let saved = automation::action_save(tx, p.second.action_id).expect("save the fix");
            automation::placement_version_set(tx, p.second.id, saved.version).expect("stand on it");
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            a_task_in_hand(tx, p.project, step.run_step.id);
            pause(tx, run.id).expect("pause");
            done(tx, step.run_step.id, None, "Looked at it.").expect("done");
            let second = def_of(tx, &run, &p.second);
            automation::step_update(
                tx,
                second.step_id.expect("the fix's step"),
                None,
                Some("fix it another way"),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
            )
            .expect("rewrite the fix");

            let Resumed { run: after, next } =
                resume(tx, run.id, None, crate::ops::automation_run::nothing_asked(), None).expect("resume");
            assert_eq!(after.status, AutomationRunStatus::Running);
            assert_eq!(next.key(), second.key(), "the step after the one it paused on, on the version it has");
            assert_eq!(next.prompt.as_deref(), Some("fix"), "the fix as it was saved when the run launched");
            assert_eq!(after.automation_version, run.automation_version, "the run stays on the version it has");
        });
    }

    #[test]
    fn stopping_hands_the_task_back_and_says_so_on_it() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            let task = a_task_in_hand(tx, p.project, step.run_step.id);

            let after = stop(tx, run.id, Ending::Canceled).expect("stop");
            assert_eq!(after.run.status, AutomationRunStatus::Canceled);
            assert_eq!(after.run.stopped_reason, None, "a person who said stop needs no reason");
            let closed = step_row(tx, step.run_step.id);
            assert_eq!(closed.status, AutomationRunStepStatus::Stopped, "the step was cut off");
            assert_eq!(closed.ended_at, after.run.ended_at, "it ended with the run");
            assert_eq!(closed.exit_id, None, "it never left through a way out");
            assert_eq!(
                read::task_status(tx.conn(), task).expect("read"),
                Some(TaskStatus::Todo),
                "a task held by a run that is gone is one nobody picks up",
            );
            assert_eq!(
                read::task(tx.conn(), task).expect("read").expect("the task").assignee_kind,
                Some(ActorKind::Human),
                "a person stopped it, so what comes next is theirs (`AMB-D-985`)",
            );
            let said = comments_on(tx, task);
            assert_eq!(said.len(), 1, "one line, saying the run is not coming back");
            assert!(said[0].contains("調べる"), "{}", said[0]);
            assert!(said[0].contains(&format!("run {}", run.id)), "{}", said[0]);
        });
    }

    /// **The task a stop hands back is announced as the AI's** (`AMB-D-367`): back to `todo`, given to
    /// the human, and the line on it — each the event a person's own write would fire, stamped `ai`, the
    /// one actor a notification sends for (`AMB-D-473`). The person it goes back to hears of it.
    #[test]
    fn the_task_a_stop_hands_back_is_announced_as_the_ai_s() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            a_task_in_hand(tx, p.project, step.run_step.id);
            let head = outbox_head(tx);

            stop(tx, run.id, Ending::Canceled).expect("stop");
            assert_eq!(
                events_after(tx, head),
                vec![
                    by_ai(TASK_STATUS_CHANGED, Some("todo")),
                    by_ai(TASK_ASSIGNED, Some("human")),
                    by_ai(COMMENT_ADDED, None),
                ]
            );
        });
    }

    /// **The line is written in the language the write was opened in, and kept as that text**
    /// (`AMB-D-976`) — a Japanese screen does not get the one English comment.
    #[test]
    fn the_line_on_the_task_is_written_in_the_readers_language() {
        with_tx_in("ja", |tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            let task = a_task_in_hand(tx, p.project, step.run_step.id);

            stop(tx, run.id, Ending::Canceled).expect("stop");
            let said = comments_on(tx, task);
            assert_eq!(said.len(), 1);
            assert_eq!(
                said[0],
                format!("オートメーションの実行がキャンセルされました。「調べる」まで進みました。（実行 {}）", run.id),
            );
        });
    }

    /// **A round that stops on a way out that halts it is filed** — to whoever the automation sends a
    /// failed round to, saying why and with the step's report — and the round's task waits on it, its
    /// own assignee left alone, so the next run does not take it straight back and stop at the same
    /// place.
    #[test]
    fn a_halted_round_is_filed_with_the_report_and_its_task_waits_on_it() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let on = crate::model::AutomationPictureOwner::Automation;
            automation::edge_add(tx, on, p.second.id, Some(ERROR_EXIT), EdgeTarget::Halt, None)
                .expect("error halts");
            let run = a_run(tx, &p.automation);
            let first = opened(tx, &run, &p.first);
            let task = a_task_in_hand(tx, p.project, first.run_step.id);
            let before = read::task(tx.conn(), task).expect("read").expect("the task");
            done(tx, first.run_step.id, None, "Looked at it.").expect("done");
            let second = opened(tx, &run, &p.second);
            let stopped = done(
                tx,
                second.run_step.id,
                way_out(tx, second.run_step.id, ERROR_EXIT),
                "Which currency should the total be in?",
            )
            .expect("done");

            assert!(matches!(stopped, Next::Halted(_)));
            let after = read::task(tx.conn(), task).expect("read").expect("the task");
            assert_eq!(after.status, TaskStatus::Todo);
            assert_eq!(after.assignee_kind, before.assignee_kind, "its assignee is left alone");
            assert_eq!(after.role_id, before.role_id, "and so is its role");
            let said = comments_on(tx, task);
            assert_eq!(said.len(), 1, "{said:?}");
            assert!(said[0].contains(&format!("run {}", run.id)), "{}", said[0]);

            let filed = filed_for(tx, run.id, task);
            assert_eq!(filed.project_id, Some(p.project), "filed in the task's own project");
            assert_eq!(filed.assignee_kind, Some(ActorKind::Human), "filed to the person");
            assert_eq!(filed.status, TaskStatus::Todo);
            assert!(!filed.draft, "filed and finished");
            assert!(filed.title.contains("直す"), "the title names the step: {}", filed.title);
            assert!(filed.title.contains(&format!("run {}", run.id)), "{}", filed.title);
            assert!(filed.notes.contains("Which currency should the total be in?"), "{}", filed.notes);
        });
    }

    /// **A filed round's notes say what happened, item by item** (`AMB-D-1139`) — why it stopped, the
    /// step and its report, the run, the task — and how many times in a row the task has stopped: one
    /// more for each failure after another, and one again once a round of it ended otherwise. Each filed
    /// task is closed before the task is taken again, as whoever it was filed to would close it — the
    /// task waits on it until then.
    #[test]
    fn a_filed_round_says_what_happened_and_how_many_times_in_a_row_its_task_stopped() {
        with_tx_in("ja", |tx| {
            let p = picture(tx, false);
            let fail = |task: Option<i64>| -> (AutomationRun, i64) {
                let run = a_run(tx, &p.automation);
                let first = opened(tx, &run, &p.first);
                let task = match task {
                    Some(task) => {
                        crate::ops::automation_report::take(tx, first.run_step.id, task).expect("take");
                        task
                    }
                    None => a_task_in_hand(tx, p.project, first.run_step.id),
                };
                step_ended(tx, first.run_step.id).expect("step ended").expect("a run to end");
                (run, task)
            };

            let closed = |filed: i64| {
                crate::ops::task::set_status(tx, filed, TaskStatus::Done, crate::model::ActorKind::Ai)
                    .expect("closed without fixing what stopped it");
            };

            let (run, task) = fail(None);
            let filed = filed_for(tx, run.id, task);
            for said in [
                format!("止まりました：AMB-T-{task} 見る\n\n"),
                "- 止まった理由：オートメーションの実行が失敗しました。".to_string(),
                "- 止まったステップ：1. 調べる\n".to_string(),
                "- そのステップの報告：（報告なし）\n".to_string(),
                format!("- 実行の番号：#{}\n", run.id),
                format!("- 元のタスク：AMB-T-{task} 見る\n"),
                "- 続けて止まった回数：1 回目".to_string(),
            ] {
                assert!(filed.notes.contains(&said), "{said:?} is not in {}", filed.notes);
            }
            closed(filed.id);

            let (run, _) = fail(Some(task));
            let filed = filed_for(tx, run.id, task);
            assert!(filed.notes.ends_with("続けて止まった回数：2 回目"), "{}", filed.notes);
            closed(filed.id);

            let run = a_run(tx, &p.automation);
            let first = opened(tx, &run, &p.first);
            crate::ops::automation_report::take(tx, first.run_step.id, task).expect("take");
            stop(tx, run.id, Ending::Canceled).expect("cancel");

            let (run, _) = fail(Some(task));
            let filed = filed_for(tx, run.id, task);
            assert!(filed.notes.ends_with("続けて止まった回数：1 回目"), "a round ended otherwise starts it again: {}", filed.notes);
        });
    }

    /// **A round filed to a role** gets that role, worked by the AI; the round's task keeps the
    /// assignee and the role it had.
    #[test]
    fn a_round_filed_to_a_role_names_the_role() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let role = automation::role_add(
                tx,
                p.automation.id,
                automation::NewRole { name: "直す人".into(), ..Default::default() },
            )
            .expect("a role");
            let to = Some(Some(crate::model::FailuresTo::Role { role_id: role.id }));
            automation::update(tx, p.automation.id, None, None, None, to, None).expect("to the role");
            let run = a_run(tx, &p.automation);
            let first = opened(tx, &run, &p.first);
            let task = a_task_in_hand(tx, p.project, first.run_step.id);
            let before = read::task(tx.conn(), task).expect("read").expect("the task");

            step_ended(tx, first.run_step.id).expect("step ended").expect("a run to end");

            let filed = filed_for(tx, run.id, task);
            assert_eq!(filed.role_id, Some(role.id), "filed to the role");
            assert_eq!(filed.assignee_kind, Some(ActorKind::Ai), "which the AI works");
            let after = read::task(tx.conn(), task).expect("read").expect("the task");
            assert_eq!(after.role_id, before.role_id, "the task's role is left alone");
            assert_eq!(after.assignee_kind, before.assignee_kind, "and so is its assignee");
        });
    }

    /// **A filed round carries the classification its automation is set to file it with** — a value
    /// closed since it was named included — and nothing the round's task has, so it finishes being
    /// created even where its project requires axes, and a role's seat can take it.
    #[test]
    fn a_round_filed_carries_its_automations_classification_and_finishes_being_created() {
        use crate::model::{DimensionCardinality, DimensionRole};
        use crate::ops::dimension::{self, NewDimension};
        with_tx(|tx| {
            let p = picture(tx, false);
            let role = automation::role_add(
                tx,
                p.automation.id,
                automation::NewRole { name: "直す人".into(), ..Default::default() },
            )
            .expect("a role");
            let product = dimension::add(
                tx,
                p.project,
                NewDimension { name: "プロダクト".into(), role: DimensionRole::Closable, ..Default::default() },
            )
            .expect("an axis");
            let old = dimension::value_add(tx, product.id, "旧版", None).expect("a value");
            let main = dimension::value_add(tx, product.id, "本体", None).expect("a value");
            let kind = dimension::add(
                tx,
                p.project,
                NewDimension { name: "作業種別".into(), cardinality: DimensionCardinality::Multi, ..Default::default() },
            )
            .expect("an axis");
            let build = dimension::value_add(tx, kind.id, "実装", None).expect("a value");
            let test = dimension::value_add(tx, kind.id, "テスト", None).expect("a value");
            let to = Some(Some(crate::model::FailuresTo::Role { role_id: role.id }));
            let values = [old.id, build.id];
            automation::update(tx, p.automation.id, None, None, None, to, Some(&values[..])).expect("to the role");
            let run = a_run(tx, &p.automation);
            let first = opened(tx, &run, &p.first);
            let task = a_task_in_hand(tx, p.project, first.run_step.id);
            for value in [main.id, test.id] {
                dimension::set(tx, task, value).expect("classify the task");
            }
            for axis in [product.id, kind.id] {
                dimension::update(tx, axis, None, None, None, None, None, None, Some(true), None, None, None)
                    .expect("required");
            }
            dimension::value_set_closed(tx, old.id, true).expect("close a value the automation names");

            step_ended(tx, first.run_step.id).expect("step ended").expect("a run to end");

            let filed = filed_for(tx, run.id, task);
            assert!(!filed.draft, "filed and finished");
            assert_eq!(filed.role_id, Some(role.id), "filed to the role");
            let mut carried = read::task_dimension_assignments(tx.conn(), filed.id).expect("read");
            carried.sort();
            let mut named = vec![(product.id, old.id), (kind.id, build.id)];
            named.sort();
            assert_eq!(carried, named, "the automation's classification, and nothing of the task's");
        });
    }

    /// **An error way out with no line after it halts the round too**, where the step's error way out
    /// returns to the action's and the automation draws nothing after that — the shape every action
    /// written from a prompt is born in, and the one a run walked into `no_way_on` before.
    #[test]
    fn an_error_way_out_nobody_drew_a_line_from_files_the_round() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let first = opened(tx, &run, &p.first);
            let task = a_task_in_hand(tx, p.project, first.run_step.id);
            done(tx, first.run_step.id, None, "Looked at it.").expect("done");
            let second = opened(tx, &run, &p.second);
            let stopped = done(
                tx,
                second.run_step.id,
                way_out(tx, second.run_step.id, ERROR_EXIT),
                "The tests would not build.",
            )
            .expect("done");

            let Next::Halted(ended) = stopped else { panic!("the run halts") };
            assert_eq!(ended.run.stopped_reason, Some(AutomationStoppedReason::Halted));
            let after = read::task(tx.conn(), task).expect("read").expect("the task");
            assert_eq!(after.status, TaskStatus::Todo);
            let filed = filed_for(tx, run.id, task);
            assert!(filed.notes.contains("The tests would not build."), "{}", filed.notes);
        });
    }

    /// The same holds for the step's own error way out, with the line inside the action rubbed out.
    #[test]
    fn a_step_error_way_out_with_no_line_inside_files_the_round() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let step = read::automation_action(tx.conn(), p.second.action_id)
                .expect("read")
                .expect("the action")
                .entry_step_id
                .expect("an entry step");
            let error = read::automation_exits_of(tx.conn(), crate::model::AutomationOwner::Step, step)
                .expect("exits")
                .into_iter()
                .find(|e| e.name == ERROR_EXIT)
                .expect("the error way out");
            let inner = read::automation_edge_for_exit(
                tx.conn(),
                crate::model::AutomationPictureOwner::Action,
                step,
                error.id,
            )
            .expect("read")
            .expect("the line it is born with");
            automation::edge_delete(tx, inner.id).expect("rub it out");
            let run = a_run(tx, &p.automation);
            let first = opened(tx, &run, &p.first);
            let task = a_task_in_hand(tx, p.project, first.run_step.id);
            done(tx, first.run_step.id, None, "Looked at it.").expect("done");
            let second = opened(tx, &run, &p.second);
            let stopped =
                done(tx, second.run_step.id, Some(error.id), "Stuck on it.").expect("done");

            let Next::Halted(ended) = stopped else { panic!("the run halts") };
            assert_eq!(ended.run.stopped_reason, Some(AutomationStoppedReason::Halted));
            filed_for(tx, run.id, task);
        });
    }

    /// A step that already carries its report onto the task is not said there twice when its round is
    /// filed.
    #[test]
    fn a_report_already_on_the_task_is_not_said_again_when_the_round_is_filed() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let on = crate::model::AutomationPictureOwner::Automation;
            automation::edge_add(tx, on, p.second.id, Some(ERROR_EXIT), EdgeTarget::Halt, None)
                .expect("error halts");
            let action = read::automation_action(tx.conn(), p.second.action_id)
                .expect("read")
                .expect("the action");
            let step = action.entry_step_id.expect("an entry step");
            automation::step_update(tx, step, None, None, None, None, Some(true), None, None, None, None, None, None, None)
                .expect("report to the task");
            let run = a_run(tx, &p.automation);
            let first = opened(tx, &run, &p.first);
            let task = a_task_in_hand(tx, p.project, first.run_step.id);
            done(tx, first.run_step.id, None, "Looked at it.").expect("done");
            let second = opened(tx, &run, &p.second);
            done(tx, second.run_step.id, way_out(tx, second.run_step.id, ERROR_EXIT), "Stuck on it.")
                .expect("done");

            let said = comments_on(tx, task);
            let times = said.iter().filter(|line| line.contains("Stuck on it.")).count();
            assert_eq!(times, 1, "{said:?}");
        });
    }

    #[test]
    fn a_run_that_reached_the_end_leaves_its_task_where_the_steps_put_it() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let first = opened(tx, &run, &p.first);
            let task = a_task_in_hand(tx, p.project, first.run_step.id);
            done(tx, first.run_step.id, None, "Looked at it.").expect("done");
            let second = opened(tx, &run, &p.second);
            crate::ops::task::set_status(tx, task, TaskStatus::Blocked, crate::model::ActorKind::Ai).expect("the step parks it");
            done(tx, second.run_step.id, None, "Fixed it.").expect("done");

            assert_eq!(status_of(tx, run.id), AutomationRunStatus::Completed);
            assert_eq!(
                read::task_status(tx.conn(), task).expect("read"),
                Some(TaskStatus::Blocked),
                "the outcome is what the steps made of it, not what the ending does to it",
            );
            assert!(
                comments_on(tx, task).is_empty(),
                "nothing went wrong, so there is nothing to tell anybody",
            );
        });
    }

    /// **A run does not complete with its task still in progress** (`AMB-D-967`). It fails with a
    /// reason of its own, and the task is handed back as any failure's is — to `todo`, with a line, with
    /// the assignee it had, and waiting on the task the round was filed as.
    #[test]
    fn a_run_that_reaches_the_end_with_its_task_in_progress_fails() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let first = opened(tx, &run, &p.first);
            let task = a_task_in_hand(tx, p.project, first.run_step.id);
            let assignee = read::task(tx.conn(), task).expect("read").expect("task").assignee_kind;
            done(tx, first.run_step.id, None, "Looked at it.").expect("done");
            let second = opened(tx, &run, &p.second);
            done(tx, second.run_step.id, None, "Fixed it.").expect("done");

            let after = read::automation_run(tx.conn(), run.id).expect("read").expect("run");
            assert_eq!(after.status, AutomationRunStatus::Failed);
            assert_eq!(after.stopped_reason, Some(AutomationStoppedReason::LeftTaskOpen));
            assert_eq!(read::task_status(tx.conn(), task).expect("read"), Some(TaskStatus::Todo));
            let back = read::task(tx.conn(), task).expect("read").expect("task");
            assert_eq!(back.assignee_kind, assignee, "its assignee is left alone");
            let said = comments_on(tx, task);
            assert_eq!(said.len(), 1, "{said:?}");
            assert!(said[0].contains("without closing the task"), "{said:?}");
            let filed = filed_for(tx, run.id, task);
            assert!(filed.title.contains("without closing the task"), "{}", filed.title);
        });
    }

    /// **A step that takes a fresh task is not opened while the one before is in progress**
    /// (`AMB-D-967`): the run fails there, and the task before is the one handed back.
    #[test]
    fn a_run_that_goes_for_the_next_task_with_the_last_in_progress_fails() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let automation = automation::add(
                tx,
                project,
                NewAutomation { name: "回し続ける".into(), failures_to: Some(crate::model::FailuresTo::Human), ..Default::default() },
            )
            .expect("add automation");
            let (first_action, first) = mk_placed(tx, &automation, "調べる", "look", "claude");
            let (_, second) = mk_placed(tx, &automation, "直す", "fix", "claude");
            mk_out(tx, &first_action, None, "タスク", AutomationPortKind::TaskTake, true);
            let on = crate::model::AutomationPictureOwner::Automation;
            automation::edge_add(tx, on, first.id, None, EdgeTarget::Go(second.id), None)
                .expect("onward");
            automation::edge_add(tx, on, second.id, None, EdgeTarget::Go(first.id), None)
                .expect("round again");
            crate::ops::test_support::start_at(tx, automation.id, first.id);

            let run = a_run(tx, &automation);
            let step = opened(tx, &run, &first);
            let task = a_task_in_hand(tx, project, step.run_step.id);
            done(tx, step.run_step.id, None, "Looked at it.").expect("done");
            let fixing = opened(tx, &run, &second);
            done(tx, fixing.run_step.id, None, "Fixed it.").expect("done");

            match open(tx, run.id, def_of(tx, &run, &first).key(), None).expect("open") {
                Opened::LeftTaskOpen { run: stopped } => {
                    assert_eq!(stopped.status, AutomationRunStatus::Failed);
                    assert_eq!(stopped.stopped_reason, Some(AutomationStoppedReason::LeftTaskOpen));
                }
                other => panic!("the next task is not taken with the last open: {other:?}"),
            }
            assert_eq!(read::task_status(tx.conn(), task).expect("read"), Some(TaskStatus::Todo));
            let walked = read::automation_run_steps_of(tx.conn(), run.id).expect("steps");
            assert_eq!(walked.len(), 2, "nothing was opened for the step that would have taken one");
        });
    }

    /// **A task the run handed back is not handed back again when the run is stopped** — a session
    /// reserved it in between, and it stays theirs: in progress, with no line from this run on it.
    #[test]
    fn stopping_after_the_task_was_handed_back_leaves_it_to_whoever_took_it_since() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let automation = automation::add(
                tx,
                project,
                NewAutomation { name: "人に返す".into(), failures_to: Some(crate::model::FailuresTo::Human), ..Default::default() },
            )
            .expect("add automation");
            let (first_action, first) = mk_placed(tx, &automation, "調べる", "look", "claude");
            let (_, second) = mk_placed(tx, &automation, "まとめる", "sum up", "claude");
            mk_out(tx, &first_action, None, "タスク", AutomationPortKind::TaskTake, true);
            let back = automation::placement_add(
                tx,
                automation.id,
                crate::ops::automation_builtin::action(tx, "hand_back_task").expect("hand back").id,
            )
            .expect("place hand back");
            let on = crate::model::AutomationPictureOwner::Automation;
            automation::edge_add(tx, on, first.id, None, EdgeTarget::Go(back.id), None).expect("→ back");
            automation::edge_add(tx, on, back.id, None, EdgeTarget::Go(second.id), None).expect("→ second");
            automation::edge_add(tx, on, second.id, None, EdgeTarget::Done, None).expect("closes");
            crate::ops::test_support::start_at(tx, automation.id, first.id);

            let run = a_run(tx, &automation);
            let step = opened(tx, &run, &first);
            let task = a_task_in_hand(tx, project, step.run_step.id);
            done(tx, step.run_step.id, None, "Not ours.").expect("done");
            let Opened::Carried { .. } =
                open(tx, run.id, def_of(tx, &run, &back).key(), None).expect("hand back")
            else {
                panic!("the hand back is carried out");
            };
            crate::ops::task::set_status(tx, task, TaskStatus::InProgress, ActorKind::Human)
                .expect("a session reserves it");
            let said_before = comments_on(tx, task);
            opened(tx, &run, &second);

            let after = stop(tx, run.id, Ending::Canceled).expect("stop");
            assert_eq!(after.run.status, AutomationRunStatus::Canceled);
            assert_eq!(read::task_status(tx.conn(), task).expect("read"), Some(TaskStatus::InProgress));
            assert_eq!(comments_on(tx, task), said_before, "no line from the run that let it go");
        });
    }

    /// **A run that fails after its task was closed leaves the task as it is** (`AMB-D-963`).
    ///
    /// A person closed the task while the step ran — the step itself cannot, `task done` being refused
    /// inside it — and then the step's program went away before `step-done`. The run still fails, the
    /// task stays done, and nothing is said on it — nobody reads a closed task.
    #[test]
    fn a_run_that_fails_after_its_task_was_closed_leaves_no_line_on_it() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            let task = a_task_in_hand(tx, p.project, step.run_step.id);
            crate::ops::task::set_status(tx, task, TaskStatus::Done, crate::model::ActorKind::Ai).expect("a person closes it");

            let ended = step_ended(tx, step.run_step.id).expect("step ended").expect("a run to end");
            assert_eq!(ended.run.status, AutomationRunStatus::Failed);
            assert_eq!(read::task_status(tx.conn(), task).expect("read"), Some(TaskStatus::Done));
            assert!(comments_on(tx, task).is_empty(), "a closed task is read by nobody");
        });
    }

    /// **A restart closes every run in one go, a closed task among them** — one closed task must not
    /// fail the sweep and leave the other runs `running`.
    #[test]
    fn a_restart_stops_a_run_whose_task_was_closed_along_with_the_rest() {
        with_tx(|tx| {
            let p = picture(tx, false);
            crate::ops::test_support::room_for_runs(tx, p.automation.id);
            let closed = a_run(tx, &p.automation);
            let step = opened(tx, &closed, &p.first);
            let task = a_task_in_hand(tx, p.project, step.run_step.id);
            crate::ops::task::set_status(tx, task, TaskStatus::Done, crate::model::ActorKind::Ai).expect("a person closes it");
            let another = a_run(tx, &p.automation);

            let caught = sweep(tx).expect("sweep");
            assert_eq!(caught.len(), 2);
            assert_eq!(status_of(tx, closed.id), AutomationRunStatus::Failed);
            assert_eq!(status_of(tx, another.id), AutomationRunStatus::Failed);
            assert!(comments_on(tx, task).is_empty(), "a closed task is read by nobody");
        });
    }

    #[test]
    fn a_restart_stops_every_run_that_was_going() {
        with_tx(|tx| {
            let p = picture(tx, false);
            crate::ops::test_support::room_for_runs(tx, p.automation.id);
            let one = a_run(tx, &p.automation);
            let under_way = opened(tx, &one, &p.first).run_step.id;
            let another = a_run(tx, &p.automation);

            let caught = sweep(tx).expect("sweep");
            assert_eq!(caught.len(), 2, "a terminal does not outlive the app that drew it");
            assert_eq!(status_of(tx, one.id), AutomationRunStatus::Failed);
            assert_eq!(status_of(tx, another.id), AutomationRunStatus::Failed);
            assert!(caught.iter().all(|r| r.stopped_reason
                == Some(AutomationStoppedReason::Crashed)));
            let closed = step_row(tx, under_way);
            assert_eq!(closed.status, AutomationRunStepStatus::Failed, "its step went with the app");
            assert!(closed.ended_at.is_some(), "a step of a run that is over is not still going");
        });
    }

    #[test]
    fn a_step_whose_program_ended_before_it_reported_fails_the_run_there_and_then() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            let task = a_task_in_hand(tx, p.project, step.run_step.id);

            let ended = step_ended(tx, step.run_step.id).expect("step ended").expect("a run to end");
            assert_eq!(ended.run.status, AutomationRunStatus::Failed);
            assert_eq!(ended.run.stopped_reason, Some(AutomationStoppedReason::Crashed));
            let closed = step_row(tx, step.run_step.id);
            assert_eq!(closed.status, AutomationRunStepStatus::Failed, "the step fell over");
            assert_eq!(closed.ended_at, ended.run.ended_at);
            assert_eq!(
                read::task_status(tx.conn(), task).expect("read"),
                Some(TaskStatus::Todo),
                "the task goes back the way it does for every failure",
            );
        });
    }

    #[test]
    fn a_paused_run_fails_too_when_the_step_it_waits_on_will_never_report() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            pause(tx, run.id).expect("pause");

            assert!(step_ended(tx, step.run_step.id).expect("step ended").is_some());
            assert_eq!(status_of(tx, run.id), AutomationRunStatus::Failed);
        });
    }

    #[test]
    fn a_program_ending_after_its_step_reported_ends_nothing() {
        // An agent that types `step-done` and then exits, and the program of a step the run has moved
        // past: both are how a step's program ordinarily goes.
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let first = opened(tx, &run, &p.first);
            a_task_in_hand(tx, p.project, first.run_step.id);
            done(tx, first.run_step.id, None, "Looked at it.").expect("done");

            assert!(step_ended(tx, first.run_step.id).expect("step ended").is_none());
            assert_eq!(status_of(tx, run.id), AutomationRunStatus::Running);

            opened(tx, &run, &p.second);
            assert!(step_ended(tx, first.run_step.id).expect("step ended").is_none());
            assert_eq!(status_of(tx, run.id), AutomationRunStatus::Running);
        });
    }

    #[test]
    fn a_program_ending_on_a_run_that_is_over_ends_nothing() {
        // A person stopping the run is also what ends the program in its pane.
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            stop(tx, run.id, Ending::Canceled).expect("stop");

            assert!(step_ended(tx, step.run_step.id).expect("step ended").is_none());
            assert_eq!(status_of(tx, run.id), AutomationRunStatus::Canceled);
        });
    }

    #[test]
    fn a_way_back_taken_more_often_than_it_may_stops_the_run() {
        with_tx(|tx| {
            let p = picture(tx, true);
            let run = a_run(tx, &p.automation);
            let first = opened(tx, &run, &p.first);
            a_task_in_hand(tx, p.project, first.run_step.id);
            done(tx, first.run_step.id, None, "Looked at it.").expect("done");

            // Round once: the way back is within its one turn.
            let second = opened(tx, &run, &p.second);
            let next = done(tx, second.run_step.id, way_out(tx, second.run_step.id, "again"), "Not yet.").expect("done");
            assert!(matches!(next, Next::Step(_)), "one turn is what it is allowed");

            // Round twice: the same way out, the same task — one turn too many.
            let twice = opened(tx, &run, &p.second);
            let stopped = done(tx, twice.run_step.id, way_out(tx, twice.run_step.id, "again"), "Still not.")
                .expect("done");
            assert!(matches!(stopped, Next::Halted(_)));
            assert_eq!(
                read::automation_run(tx.conn(), run.id).expect("read").expect("run").stopped_reason,
                Some(AutomationStoppedReason::MaxTimes),
            );
        });
    }

    /// A failure leaves the top of the tab once somebody says they saw it, and lands in the history.
    /// Nothing but a failure can be marked, and marking it twice keeps the first time.
    #[test]
    fn a_failure_someone_has_seen_moves_to_the_history() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let failed = a_run(tx, &p.automation);
            ended(tx, failed.clone(), Ending::Failed(AutomationStoppedReason::Crashed)).expect("fail");
            let canceled = a_run(tx, &p.automation);
            stop(tx, canceled.id, Ending::Canceled).expect("cancel");

            let live = read::automation_runs_live(tx.conn()).expect("live");
            assert!(live.iter().any(|one| one.id == failed.id), "a failure waits to be seen");
            assert!(live.iter().all(|one| one.id != canceled.id), "a cancel needs nobody");

            let seen = acknowledge(tx, failed.id, ActorKind::Ai).expect("acknowledge");
            assert!(seen.acknowledged_at.is_some());
            assert_eq!(seen.acknowledged_by_kind, Some(ActorKind::Ai), "whose mark it is is kept");
            let live = read::automation_runs_live(tx.conn()).expect("live");
            assert!(live.iter().all(|one| one.id != failed.id));
            let history: Vec<i64> = read::automation_runs_history(tx.conn(), None, None, 0, 20)
                .expect("history")
                .runs
                .into_iter()
                .map(|one| one.id)
                .collect();
            assert_eq!(history, vec![canceled.id, failed.id], "newest first");

            let again = acknowledge(tx, failed.id, ActorKind::Human).expect("again");
            assert_eq!(again.acknowledged_at, seen.acknowledged_at, "the first time is kept");
            assert_eq!(again.acknowledged_by_kind, Some(ActorKind::Ai), "and so is who set it");
            let refused = acknowledge(tx, canceled.id, ActorKind::Human).expect_err("only a failure");
            assert!(refused.to_string().contains("only a failed run"), "{refused}");
        });
    }

    /// The history is read a page at a time, narrowed to one ending or one project, and says how many
    /// runs the whole narrowing holds — the pager's "21–40 of 115".
    #[test]
    fn the_history_is_read_a_page_at_a_time_and_narrowed_by_ending_and_project() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let mut completed = Vec::new();
            for _ in 0..3 {
                let run = a_run(tx, &p.automation);
                ended(tx, run.clone(), Ending::Completed).expect("complete");
                completed.push(run.id);
            }
            let canceled = a_run(tx, &p.automation);
            stop(tx, canceled.id, Ending::Canceled).expect("cancel");
            let unseen = a_run(tx, &p.automation);
            ended(tx, unseen.clone(), Ending::Failed(AutomationStoppedReason::Crashed)).expect("fail");
            let seen = a_run(tx, &p.automation);
            ended(tx, seen.clone(), Ending::Failed(AutomationStoppedReason::Crashed)).expect("fail");
            acknowledge(tx, seen.id, ActorKind::Human).expect("acknowledge");

            let ids = |page: &read::RunHistoryPage| page.runs.iter().map(|one| one.id).collect::<Vec<_>>();

            let first = read::automation_runs_history(tx.conn(), None, None, 0, 2).expect("page");
            assert_eq!(first.total, 5, "an unseen failure is not history yet");
            assert_eq!(ids(&first), vec![seen.id, canceled.id], "newest first");
            let second = read::automation_runs_history(tx.conn(), None, None, 2, 2).expect("page");
            assert_eq!(ids(&second), vec![completed[2], completed[1]]);
            let last = read::automation_runs_history(tx.conn(), None, None, 4, 2).expect("page");
            assert_eq!(ids(&last), vec![completed[0]]);

            let only = |outcome| {
                read::automation_runs_history(tx.conn(), None, Some(outcome), 0, 20).expect("page")
            };
            assert_eq!(only(read::RunOutcome::Completed).total, 3);
            assert_eq!(ids(&only(read::RunOutcome::Failed)), vec![seen.id]);
            assert_eq!(ids(&only(read::RunOutcome::Canceled)), vec![canceled.id]);
            // Every ending is counted whichever one the page was narrowed to — what each chip says.
            let endings = read::RunEndings { completed: 3, failed: 1, canceled: 1 };
            assert_eq!(first.by_ending, endings);
            assert_eq!(only(read::RunOutcome::Canceled).by_ending, endings);

            let here = read::automation_runs_history(tx.conn(), Some(p.project), None, 0, 20)
                .expect("page");
            assert_eq!(here.total, 5);
            let elsewhere = read::automation_runs_history(tx.conn(), Some(p.project + 1), None, 0, 20)
                .expect("page");
            assert_eq!((elsewhere.total, elsewhere.runs.len()), (0, 0));
            assert_eq!(elsewhere.by_ending, read::RunEndings::default(), "counted within the project");
        });
    }

    #[test]
    fn a_run_that_is_over_cannot_be_stopped_again() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            stop(tx, run.id, Ending::Canceled).expect("stop");
            let refused = stop(tx, run.id, Ending::Canceled).expect_err("it is over already");
            assert!(refused.to_string().contains("over already"), "{refused}");
        });
    }

    /// **An action of two steps, placed after a spot that takes a task.** The first step inside goes on
    /// to the second, and the second returns to the action's done way out, which closes the run on
    /// the automation's picture. `back` gives the second step a way round to itself inside the action,
    /// capped at one turn.
    struct Inside {
        automation: Automation,
        project: i64,
        first: crate::model::AutomationPlacement,
        second: crate::model::AutomationPlacement,
        write: crate::model::AutomationStep,
        review: crate::model::AutomationStep,
    }

    fn two_steps_inside(tx: &WriteTx<'_>, back: bool) -> Inside {
        use crate::model::AutomationPictureOwner::{Action, Automation as OnAutomation};
        let project = mk_project(tx, "amenbo");
        let automation = automation::add(
            tx,
            project,
            NewAutomation { name: "書いて見直す".into(), failures_to: Some(crate::model::FailuresTo::Human), ..Default::default() },
        )
        .expect("add automation");
        let (first_action, first) = mk_placed(tx, &automation, "調べる", "look", "claude");
        let (second_action, second) = mk_placed(tx, &automation, "書く", "write", "claude");
        mk_out(tx, &first_action, None, "タスク", AutomationPortKind::TaskTake, true);
        automation::edge_add(tx, OnAutomation, first.id, None, EdgeTarget::Go(second.id), None)
            .expect("onward");
        automation::edge_add(tx, OnAutomation, second.id, None, EdgeTarget::Done, None)
            .expect("closes");

        let write = crate::ops::test_support::only_step(tx, &second_action);
        let review = automation::step_add(
            tx,
            second_action.id,
            automation::NewStep::new("見直す", "review"),
        )
        .expect("second step");
        automation::placement_step_set(tx, second.id, review.id, "claude", None)
            .expect("choose who carries it out");
        // The first step no longer leaves the action: it goes on to the second inside it.
        let done_exit = exit_id(tx, crate::model::AutomationOwner::Step, write.id, None);
        let leaves = read::automation_edge_for_exit(tx.conn(), Action, write.id, done_exit)
            .expect("read")
            .expect("the line out of the first step");
        automation::edge_update(tx, leaves.id, Some(EdgeTarget::Go(review.id)), None)
            .expect("on to the second step");
        automation::edge_add(tx, Action, review.id, None, EdgeTarget::Exit(None), None)
            .expect("the second step leaves the action");
        if back {
            automation::exit_add(tx, crate::model::AutomationOwner::Step, review.id, Some("again"))
                .expect("way back");
            automation::edge_add(tx, Action, review.id, Some("again"), EdgeTarget::Go(review.id), Some(1))
                .expect("back");
        }
        crate::ops::test_support::start_at(tx, automation.id, first.id);
        Inside { automation, project, first, second, write, review }
    }

    /// One step of one placement, as the run reads it.
    fn copy_of(
        tx: &WriteTx<'_>,
        run: &AutomationRun,
        placement: &crate::model::AutomationPlacement,
        step: &crate::model::AutomationStep,
    ) -> AutomationRunDef {
        crate::ops::automation_run::current_defs(tx.conn(), run.id)
            .expect("defs")
            .into_iter()
            .find(|d| d.placement_id == Some(placement.id) && d.step_id == Some(step.id))
            .expect("the step")
    }

    fn opened_step(tx: &WriteTx<'_>, run: &AutomationRun, def: &AutomationRunDef) -> Opening {
        match open(tx, run.id, def.key(), None).expect("open") {
            Opened::Ready(opening) => *opening,
            Opened::Stopped { missing, .. } => panic!("stopped for {missing:?}"),
            Opened::NoAgent { agent, .. } => panic!("cannot start {agent}"),
            Opened::Carried { .. } | crate::ops::automation_step::Opened::Waiting { .. } | crate::ops::automation_step::Opened::LeftToWait { .. } | crate::ops::automation_step::Opened::LetGo { .. } | crate::ops::automation_step::Opened::Holding { .. } => panic!("not a built-in"),
            Opened::LeftTaskOpen { .. } => panic!("left a task open"),
            Opened::Script(_) => panic!("not a script"),
            Opened::WaitsForRoom { .. } => panic!("not kept out of an action"),
        }
    }

    fn stepped_to(next: Next) -> AutomationRunDef {
        match next {
            Next::Step(def) => *def,
            other => panic!("expected a step, got {other:?}"),
        }
    }

    /// **A launch opens every step inside a placed action into one column** (`AMB-T-5313`), each row
    /// saying which placement it came from — and the run walks the steps inside before it leaves the
    /// action by the way out the last of them returns to.
    #[test]
    fn a_run_walks_the_steps_inside_an_action_and_leaves_it_where_the_last_returns() {
        with_tx(|tx| {
            let p = two_steps_inside(tx, false);
            let run = a_run(tx, &p.automation);
            let defs = crate::ops::automation_run::current_defs(tx.conn(), run.id).expect("defs");
            assert_eq!(defs.len(), 3, "one step for the first placement, two for the second");
            let second_rows: Vec<_> =
                defs.iter().filter(|d| d.placement_id == Some(p.second.id)).collect();
            assert_eq!(
                second_rows.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(),
                vec!["書く", "見直す"],
                "a row per step, named after the step",
            );

            let first = opened(tx, &run, &p.first);
            a_task_in_hand(tx, p.project, first.run_step.id);
            let next = stepped_to(done(tx, first.run_step.id, None, "Looked.").expect("done"));
            assert_eq!(next.key(), copy_of(tx, &run, &p.second, &p.write).key(), "the action's entry first");

            let write = opened_step(tx, &run, &next);
            let next = stepped_to(done(tx, write.run_step.id, None, "Wrote.").expect("done"));
            assert_eq!(next.key(), copy_of(tx, &run, &p.second, &p.review).key(), "then on inside it");
            match crate::ops::automation_run::next_def(tx.conn(), run.id).expect("next") {
                crate::ops::automation_run::Waiting::Step(def) => assert_eq!(def.key(), next.key()),
                other => panic!("the watcher reads the same step: {other:?}"),
            }

            let review = opened_step(tx, &run, &next);
            let over = done(tx, review.run_step.id, None, "Reviewed.").expect("done");
            assert!(matches!(over, Next::Closed(_)), "the action's way out closes the run: {over:?}");
        });
    }

    /// **A value crosses the action's edge only along the wires drawn to it.** The step that produced
    /// it wires it into the action's way out; the automation wires that on to the next placement; and
    /// the action there wires its input on to the step inside.
    #[test]
    fn a_value_reaches_a_step_inside_an_action_along_the_wires_across_both_edges() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let automation = automation::add(
                tx,
                project,
                NewAutomation { name: "渡す".into(), failures_to: Some(crate::model::FailuresTo::Human), ..Default::default() },
            )
            .expect("add automation");
            let (first_action, first) = mk_placed(tx, &automation, "調べる", "look", "claude");
            let (second_action, second) = mk_placed(tx, &automation, "直す", "fix", "claude");
            mk_out(tx, &first_action, None, "タスク", AutomationPortKind::TaskTake, true);
            mk_out(tx, &first_action, None, "note", AutomationPortKind::Value, false);
            crate::ops::test_support::mk_in(tx, &second_action, "note", AutomationPortKind::Value, true);
            let on = crate::model::AutomationPictureOwner::Automation;
            automation::wire_add(tx, on, first.id, None, "note", second.id, "note").expect("wire");
            automation::edge_add(tx, on, first.id, None, EdgeTarget::Go(second.id), None)
                .expect("onward");
            automation::edge_add(tx, on, second.id, None, EdgeTarget::Done, None).expect("closes");
            crate::ops::test_support::start_at(tx, automation.id, first.id);

            let run = a_run(tx, &automation);
            let looked = opened(tx, &run, &first);
            a_task_in_hand(tx, project, looked.run_step.id);
            crate::ops::automation_report::out(
                tx,
                looked.run_step.id,
                crate::ops::test_support::out_port(tx, looked.run_step.id, None, "note"),
                crate::ops::automation_report::Produced::Value("the third paragraph"),
            )
            .expect("out");
            let next = stepped_to(done(tx, looked.run_step.id, None, "Looked.").expect("done"));
            let fixing = opened_step(tx, &run, &next);
            assert!(fixing.text.contains("the third paragraph"), "{}", fixing.text);
        });
    }

    /// **A line going down is never counted, whatever limit it carries** (`AMB-T-5440`). A loop that
    /// goes back from the second step to the first takes the line down between them once per turn, so
    /// counting that line too would stop the loop at its limit rather than at the way back's.
    #[test]
    fn a_line_going_down_inside_a_loop_does_not_stop_the_run() {
        with_tx(|tx| {
            use crate::model::AutomationPictureOwner::Action;
            let p = two_steps_inside(tx, false);
            let down = read::automation_edge_for_exit(
                tx.conn(),
                Action,
                p.write.id,
                exit_id(tx, crate::model::AutomationOwner::Step, p.write.id, None),
            )
            .expect("read")
            .expect("the line down to the second step");
            automation::edge_update(tx, down.id, None, Some(Some(1))).expect("a limit of one");
            automation::exit_add(tx, crate::model::AutomationOwner::Step, p.review.id, Some("again"))
                .expect("way back");
            automation::edge_add(tx, Action, p.review.id, Some("again"), EdgeTarget::Go(p.write.id), Some(3))
                .expect("back to the first step");

            let run = a_run(tx, &p.automation);
            let back_copy = copy_of(tx, &run, &p.second, &p.review);
            let lines: Vec<crate::model::RunDefExit> =
                serde_json::from_str(&back_copy.exits).expect("exits");
            let again = lines.iter().find(|e| e.name == "again").expect("again");
            assert_eq!(again.then.as_ref().and_then(|l| l.max_times), Some(3), "the way back keeps its limit");
            let down_copy: Vec<crate::model::RunDefExit> =
                serde_json::from_str(&copy_of(tx, &run, &p.second, &p.write).exits).expect("exits");
            assert_eq!(
                down_copy.iter().find(|e| e.name == crate::model::DONE_EXIT).and_then(|e| e.then.as_ref()).and_then(|l| l.max_times),
                None,
                "the line down keeps none",
            );

            let first = opened(tx, &run, &p.first);
            a_task_in_hand(tx, p.project, first.run_step.id);
            let mut next = stepped_to(done(tx, first.run_step.id, None, "Looked.").expect("done"));
            for turn in 0..2 {
                let write = opened_step(tx, &run, &next);
                next = stepped_to(done(tx, write.run_step.id, None, "Wrote.").expect("done"));
                assert_eq!(next.key(), copy_of(tx, &run, &p.second, &p.review).key(), "down again, turn {turn}");
                let review = opened_step(tx, &run, &next);
                next = stepped_to(
                    done(tx, review.run_step.id, way_out(tx, review.run_step.id, "again"), "Not yet.")
                        .expect("done"),
                );
            }
            let write = opened_step(tx, &run, &next);
            let next = stepped_to(done(tx, write.run_step.id, None, "Wrote.").expect("done"));
            assert_eq!(next.key(), copy_of(tx, &run, &p.second, &p.review).key(), "the third time down too");
        });
    }

    /// **A way back drawn inside an action is held to its limit there**, counted on the step it leaves
    /// within the placement the run is walking.
    #[test]
    fn a_way_back_inside_an_action_taken_too_often_stops_the_run() {
        with_tx(|tx| {
            let p = two_steps_inside(tx, true);
            let run = a_run(tx, &p.automation);
            let first = opened(tx, &run, &p.first);
            a_task_in_hand(tx, p.project, first.run_step.id);
            let next = stepped_to(done(tx, first.run_step.id, None, "Looked.").expect("done"));
            let write = opened_step(tx, &run, &next);
            let next = stepped_to(done(tx, write.run_step.id, None, "Wrote.").expect("done"));

            let review = opened_step(tx, &run, &next);
            let next = stepped_to(done(tx, review.run_step.id, way_out(tx, review.run_step.id, "again"), "Not yet.").expect("done"));
            assert_eq!(next.key(), copy_of(tx, &run, &p.second, &p.review).key(), "one turn is allowed");
            let twice = opened_step(tx, &run, &next);
            let stopped = done(tx, twice.run_step.id, way_out(tx, twice.run_step.id, "again"), "Still not.").expect("done");
            assert!(matches!(stopped, Next::Halted(_)));
            assert_eq!(
                read::automation_run(tx.conn(), run.id).expect("read").expect("run").stopped_reason,
                Some(AutomationStoppedReason::MaxTimes),
            );
        });
    }

    /// **A pause does not take hold between two steps of one action** (`AMB-D-1002`): the line from
    /// the first to the second is inside the action, so the run goes on to the second and is still
    /// asked to pause at the end of the action.
    #[test]
    fn a_pause_waits_past_a_step_that_goes_on_inside_its_action() {
        with_tx(|tx| {
            let p = two_steps_inside(tx, false);
            let run = a_run(tx, &p.automation);
            let first = opened(tx, &run, &p.first);
            a_task_in_hand(tx, p.project, first.run_step.id);
            let next = stepped_to(done(tx, first.run_step.id, None, "Looked.").expect("done"));
            let write = opened_step(tx, &run, &next);

            pause(tx, run.id).expect("pause");
            let next = stepped_to(done(tx, write.run_step.id, None, "Wrote.").expect("done"));
            assert_eq!(next.key(), copy_of(tx, &run, &p.second, &p.review).key(), "on to the second step");
            let still = read::automation_run(tx.conn(), run.id).expect("read").expect("the run");
            assert_eq!(still.status, AutomationRunStatus::Running, "not paused half way through the action");
            assert!(still.pause_requested, "and still asked to pause at the end of it");
        });
    }

    /// **A paused run is canceled at once** (`AMB-D-1002`), and its task goes back as any cancel's
    /// does: to `todo`, the person's, with a line saying so.
    #[test]
    fn canceling_a_paused_run_ends_it_and_hands_the_task_back() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            let task = a_task_in_hand(tx, p.project, step.run_step.id);
            pause(tx, run.id).expect("pause");
            done(tx, step.run_step.id, None, "Looked at it.").expect("done");

            let ended = cancel(tx, run.id).expect("cancel");
            assert_eq!(ended.run.status, AutomationRunStatus::Canceled);
            assert!(ended.run.ended_at.is_some());
            let after = read::task(tx.conn(), task).expect("read").expect("the task");
            assert_eq!(after.status, TaskStatus::Todo);
            assert_eq!(after.assignee_kind, Some(ActorKind::Human), "it is the person's turn");
            assert!(!comments_on(tx, task).is_empty(), "and it was told what happened");
        });
    }

    /// **A run still going is not canceled** (`AMB-D-1002`): the refusal names the two ways on, and
    /// the run and its task are left as they were. A run that is over is refused as well.
    #[test]
    fn canceling_a_run_still_going_is_refused_and_leaves_it_going() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            let task = a_task_in_hand(tx, p.project, step.run_step.id);

            let refused = cancel(tx, run.id).expect_err("a running run is not canceled");
            let said = refused.to_string();
            assert!(said.contains("Pause it first") && said.contains("force-cancel"), "{said}");
            assert_eq!(status_of(tx, run.id), AutomationRunStatus::Running);
            assert_eq!(read::task_status(tx.conn(), task).expect("read"), Some(TaskStatus::InProgress));

            stop(tx, run.id, Ending::Canceled).expect("force-cancel");
            assert!(cancel(tx, run.id).is_err(), "a run that is over has nothing to cancel");
        });
    }

    /// **A failed round is reached from the task it was filed as**, whatever has become of its run
    /// since: an acknowledged failure has left the "running" tab, and the task is still the way back.
    #[test]
    fn the_round_a_task_was_filed_as_is_read_from_the_task() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let first = opened(tx, &run, &p.first);
            let task = a_task_in_hand(tx, p.project, first.run_step.id);
            step_ended(tx, first.run_step.id).expect("step ended").expect("a run to end");
            let filed = filed_for(tx, run.id, task);

            let round = read::automation_run_task_of_incident(tx.conn(), filed.id).expect("read").expect("the round");
            assert_eq!(round.run_id, run.id);

            acknowledge(tx, run.id, ActorKind::Ai).expect("acknowledge");
            let round = read::automation_run_task_of_incident(tx.conn(), filed.id).expect("read").expect("the round");
            assert_eq!(round.run_id, run.id, "an acknowledged failure is still reached");

            assert!(read::automation_run_task_of_incident(tx.conn(), task).expect("read").is_none(), "the round's own task was filed as nothing");
        });
    }

    /// **An agent's step that failed its run keeps its terminal's screen**, so the round can be read
    /// once the terminal is gone — and only that step, only once, and only where the run failed.
    #[test]
    fn a_failed_agent_step_keeps_its_terminal_screen() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let first = opened(tx, &run, &p.first);
            a_task_in_hand(tx, p.project, first.run_step.id);
            let screen = "uploading v2.4.0   \nError: upload failed (HTTP 503)\n\n   \n";
            assert!(!keep_failed_screen(tx, first.run_step.id, screen, None).expect("keep"), "a step under way keeps nothing");

            step_ended(tx, first.run_step.id).expect("step ended").expect("a run to end");
            assert!(keep_failed_screen(tx, first.run_step.id, screen, Some(1)).expect("keep"));
            assert_eq!(step_row(tx, first.run_step.id).output_tail, "uploading v2.4.0\nError: upload failed (HTTP 503)");
            assert_eq!(step_row(tx, first.run_step.id).exit_code, Some(1), "what its program exited with is kept beside it");
            assert!(!keep_failed_screen(tx, first.run_step.id, "later", None).expect("keep"), "what it kept stays");
            assert!(!keep_failed_screen(tx, first.run_step.id + 1000, screen, None).expect("keep"), "no such step");
        });
    }

    /// A step whose run went on, or ended otherwise than failing, keeps nothing.
    #[test]
    fn a_step_whose_run_did_not_fail_keeps_no_screen() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let first = opened(tx, &run, &p.first);
            a_task_in_hand(tx, p.project, first.run_step.id);
            done(tx, first.run_step.id, None, "Looked at it.").expect("done");
            assert!(!keep_failed_screen(tx, first.run_step.id, "on screen", None).expect("keep"), "the run went on");
            stop(tx, run.id, Ending::Canceled).expect("cancel");
            assert!(!keep_failed_screen(tx, first.run_step.id, "on screen", None).expect("keep"), "canceled, not failed");
            assert_eq!(step_row(tx, first.run_step.id).output_tail, "");
        });
    }

    #[test]
    fn a_screen_is_kept_from_its_end() {
        let long = format!("{}\nlast line", "あ".repeat(crate::ops::automation_script::TAIL_BYTES));
        let kept = screen_as_kept(&long);
        assert!(kept.len() <= crate::ops::automation_script::TAIL_BYTES);
        assert!(kept.ends_with("\nlast line"));
        assert_eq!(screen_as_kept("\n  \n"), "");
    }
}
