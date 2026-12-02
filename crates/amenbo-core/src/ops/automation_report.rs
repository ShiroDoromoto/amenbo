//! What a step says back, and what the run does with it: the task it took, the things it produced, and
//! the way out it left through.
//!
//! **The end of a step is something it says, never something watched for.** A process that exits has
//! told us only that it is gone — not whether the work was done, which way out was taken, or what came
//! of it. So a step ends by reporting ([`done`]), and a process that dies without one is a crash, which
//! is a different fact and handled where a run is stopped ([`super::automation_run`]). A clean-room
//! step's agent says it in a file of its room, read once it has ended ([`room_left`]).
//!
//! **Three doors, in the order a step walks them.** [`take`] reserves the task the run is about and
//! declares it in one act, since a task reserved but not declared is one nobody can trace back to the
//! run — it is the built-ins' (`AMB-D-964`), and no command an agent types reaches it. [`out`] puts
//! down each thing the step produced, on the port it was declared as. [`done`] names the way out, and
//! that way out is the whole condition the next step is chosen by.
//!
//! **An output is one way out's, and a value is put down on it.** Two ways out of one step may each
//! declare an output called `report`, and they are two port rows with two ids (`AMB-D-961`). [`out`]
//! names the row, so the way out a value belongs to is known the moment it is put down. A value put down
//! on another way out than the one the step leaves by is kept as the record of what the step did, and
//! handed on by nothing: a wire finds a value by the way out and the port it left through.

use crate::error::{Error, Result};
use crate::model::{
    ActorKind, AttachmentTarget, AutomationPauseKind, AutomationPictureOwner, AutomationPortDirection,
    AutomationPortFill, AutomationPortKind, AutomationRun, AutomationRunDef, AutomationRunStep,
    AutomationRunStepStatus, AutomationRunTask, AutomationRunValue, AutomationStoppedReason,
    RunDefExit, RunDefLine, RunDefPort, Task, TaskStatus, DONE_EXIT, ERROR_EXIT,
};
use crate::ops::automation_failure::{Failure, FailureKind};
use crate::ops::automation_run::{self, Onward};
use crate::ops::automation_stop::{self, Ended, Ending};
use crate::ops::emit_create;
use rusqlite::Connection;
use crate::store_engine::{read, record, WriteTx};
use crate::time::Timestamp;

/// What one thing a step produced actually is. Which of the three a port takes is its declared kind's
/// to say, and a payload that does not match it is refused rather than written into a column nobody
/// will read.
#[derive(Clone, Copy, Debug)]
pub enum Produced<'a> {
    /// Text, for a `value` port.
    Value(&'a str),
    /// A file, already attached to this step execution, for a `file` port.
    File(i64),
    /// A task this step created, for a `task_make` port.
    Task(i64),
}

/// What the run does next, once a step has reported.
#[derive(Clone, Debug)]
pub enum Next {
    /// Open a terminal on this step ([`super::automation_step::open`] takes it from here).
    Step(Box<AutomationRunDef>),
    /// The run is over ([`super::automation_stop::Ended`]).
    Closed(Ended),
    /// The run is stopped and a person is owed a look — either because the way out says so, or because
    /// nothing says what happens after it.
    Halted(Ended),
    /// Somebody pressed pause while this step's action was under way, and this step ended the action.
    /// The next step is not opened; the run keeps its task ([`super::automation_stop::resume`] picks it up from the
    /// same way out).
    Paused(Ended),
}

/// `<what> '<id>' not found`, the uncoded refusal the automation entities take
/// ([`crate::ops::automation`] says why).
fn not_found(what: &str, id: i64) -> Error {
    Error::not_found(format!("{what} '{id}' not found"))
}

/// The execution a step is speaking for, refused unless it is still running: a step that has reported
/// has had its way out read and its values stamped, and a second report would be rewriting history
/// somebody has already acted on.
fn live_execution(tx: &WriteTx<'_>, run_step_id: i64) -> Result<AutomationRunStep> {
    let run_step = read::automation_run_step(tx.conn(), run_step_id)?
        .ok_or_else(|| not_found("step execution", run_step_id))?;
    if run_step.status != AutomationRunStepStatus::Running {
        return Err(Error::invalid(format!(
            "step execution '{run_step_id}' is {}, and only a running one still has anything to say",
            run_step.status.as_str()
        )));
    }
    Ok(run_step)
}

/// The step this execution ran, as its run reads it — what it was asked to do, and the only thing its
/// declarations are read from.
fn def_of(tx: &WriteTx<'_>, run_step: &AutomationRunStep) -> Result<AutomationRunDef> {
    crate::ops::automation_run::def_of(tx.conn(), run_step)?.ok_or_else(|| not_found("step of a run", run_step.id))
}

/// The ways out this step was launched carrying, and what each of them hands on.
fn exits_of(def: &AutomationRunDef) -> Result<Vec<RunDefExit>> {
    serde_json::from_str(&def.exits).map_err(Error::from)
}

/// Find one declared output by its id, and the way out it hangs on.
fn declared_out(exits: &[RunDefExit], port_id: i64) -> Option<(&RunDefExit, &RunDefPort)> {
    exits.iter().find_map(|e| e.outs.iter().find(|p| p.id == port_id).map(|p| (e, p)))
}

/// **What one of this step's declared outputs carries**, by its id — `None` where the step declares no
/// output of that id.
///
/// It is read **before** a value is put down, because what a port takes decides which command says it:
/// a value and a file go down with `automation step-out`, the task the run is about is reserved and
/// handed on in one act by [`take`], which only a built-in calls, and a task the step raised along the
/// way goes down with `out` too, as an id. A caller that guessed would be refused by [`put`] with a sentence about kinds, which is not the
/// sentence somebody typing needs.
pub fn out_kind(
    conn: &Connection,
    run_step_id: i64,
    port_id: i64,
) -> Result<Option<AutomationPortKind>> {
    let run_step = read::automation_run_step(conn, run_step_id)?
        .ok_or_else(|| not_found("step execution", run_step_id))?;
    let def = crate::ops::automation_run::def_of(conn, &run_step)?
        .ok_or_else(|| not_found("step of a run", run_step.id))?;
    Ok(declared_out(&exits_of(&def)?, port_id).map(|(_, port)| port.kind))
}

// ───────────────────────── take ─────────────────────────

/// **Take the task this stretch of the run is about**: reserve it and declare it in one act. The
/// built-ins that take a task and file one call it (`AMB-D-964`); a step's agent has no command that does.
///
/// Reserving alone would leave a task held by nobody the store can name; declaring alone would hand a
/// task on to later steps while another session was working it. So the two are one command, and it
/// succeeds only from `todo` — the compare-and-swap every reservation goes through
/// ([`crate::ops::task::set_status`]), refusal and all.
///
/// **A step takes its task on one way out.** Where the step declares a `task_take` output on several,
/// there is no answer to which of them the task was handed on through, and one picked here would be
/// wrong half the time.
pub fn take(tx: &WriteTx<'_>, run_step_id: i64, task_id: i64) -> Result<Task> {
    let run_step = live_execution(tx, run_step_id)?;
    let def = def_of(tx, &run_step)?;
    let exits = exits_of(&def)?;
    let takes: Vec<(&RunDefExit, &RunDefPort)> = exits
        .iter()
        .flat_map(|e| e.outs.iter().filter(|p| p.kind == AutomationPortKind::TaskTake).map(move |p| (e, p)))
        .collect();
    let (exit, port) = match takes.len() {
        1 => takes[0],
        0 => {
            return Err(Error::invalid(format!(
                "step '{}' declares no task to take — a step that takes one says so on a way out",
                def.name
            )))
        }
        n => {
            return Err(Error::invalid(format!(
                "step '{}' declares a task to take on {n} ways out, and which of them handed it on is \
                 not a thing this can answer — declare it on one",
                def.name
            )))
        }
    };
    in_the_runs_project(tx, &run_step, task_id)?;
    let task = crate::ops::task::set_status(tx, task_id, TaskStatus::InProgress, ActorKind::Ai)?;
    // The round is worked under the task's role, where it is one the run takes tasks of — the role the
    // run is a seat of (`automation_run::roles_started`) — what says where the round goes on to.
    let role = match task.role_id {
        Some(role) if automation_run::roles_started(tx.conn(), run_step.run_id)?.contains(&role) => Some(role),
        _ => None,
    };
    // The stretch is what the task belongs to: a run walks several in turn, and every step of this one
    // is about this task from here on.
    if let Some(stretch_id) = run_step.run_task_id {
        if let Some(before) = read::automation_run_task(tx.conn(), stretch_id)? {
            let mut after = before.clone();
            after.task_id = Some(task.id);
            after.role_id = role;
            after.updated_at = Timestamp::now();
            crate::ops::emit_update(
                tx,
                record::automation_run_task(&before),
                record::automation_run_task(&after),
            )?;
        }
    }
    put(tx, &run_step, port, exit, Produced::Task(task.id))?;
    Ok(task)
}

// ───────────────────────── out ─────────────────────────

/// **Put down one thing this step produced**, on the output its id names — which is also the way out
/// it belongs to, for the reason this module opens with.
///
/// What is checked is that the id is one of this step's outputs and that what is being put down is the
/// kind the declaration asked for — a file written into a `value` port would be a row no wire could
/// carry and no screen could draw. An id that is not an output here is refused naming the ones that
/// are, so the agent types it again from the list. A task is also checked to be one of the run's
/// project ([`in_the_runs_project`]).
///
/// Putting the same output down twice replaces the first: a step that corrects itself before reporting
/// is saying the later one is the answer, and two rows on one port would leave a wire choosing.
///
/// **An output Amenbo fills on the error way out is refused** (`AMB-D-1234`): it says how the step fell
/// over, which is the run's to write ([`failed`]), not the step's.
pub fn out(
    tx: &WriteTx<'_>,
    run_step_id: i64,
    port_id: i64,
    produced: Produced<'_>,
) -> Result<AutomationRunValue> {
    let run_step = live_execution(tx, run_step_id)?;
    let def = def_of(tx, &run_step)?;
    let exits = exits_of(&def)?;
    let (exit, port) = declared_out(&exits, port_id).ok_or_else(|| {
        let declared = exits
            .iter()
            .flat_map(|e| e.outs.iter())
            .filter(|p| p.fills.is_none())
            .map(|p| format!("{} ({})", p.id, p.name))
            .collect::<Vec<_>>();
        Error::invalid(match declared.is_empty() {
            true => format!("step '{}' declares nothing to hand on", def.name),
            false => format!(
                "step '{}' declares no output '{port_id}' — the ones it does: {}",
                def.name,
                declared.join(", ")
            ),
        })
    })?;
    if port.fills.is_some() {
        return Err(Error::invalid(format!(
            "output '{}' ({port_id}) is one Amenbo fills when the step falls over — a step does not put it \
             down",
            port.name
        )));
    }
    if let Produced::Task(task_id) = produced {
        in_the_runs_project(tx, &run_step, task_id)?;
    }
    put(tx, &run_step, port, exit, produced)
}

/// **Write down how the step fell over** on the outputs Amenbo fills on its error way out
/// (`AMB-D-1234`): the kind's word, the reason, and the time it can be tried again from as RFC 3339 in
/// UTC — the shape the built-in "wait" reads. One the failure says nothing for is left empty, as is
/// every one the step's version does not declare: a version saved before error ways out carried them
/// has none to write.
pub(crate) fn failed(
    tx: &WriteTx<'_>,
    run_step: &AutomationRunStep,
    exits: &[RunDefExit],
    failure: &Failure,
) -> Result<()> {
    let error = error_exit(exits)?;
    let time = failure.until.as_ref().map(Timestamp::to_rfc3339_z);
    for port in &error.outs {
        let value = match port.fills {
            None => continue,
            Some(AutomationPortFill::Kind) => Some(failure.kind.word()),
            Some(AutomationPortFill::Reason) => Some(failure.reason.as_str()),
            Some(AutomationPortFill::Time) => time.as_deref(),
        };
        if let Some(value) = value.filter(|v| !v.trim().is_empty()) {
            put(tx, run_step, port, error, Produced::Value(value))?;
        }
    }
    Ok(())
}

/// Whether the step has already written down how it fell over ([`failed`]) — so [`done`] says it only
/// for a step nothing said it for.
fn said_how_it_failed(tx: &WriteTx<'_>, run_step_id: i64, error: &RunDefExit) -> Result<bool> {
    let filled: Vec<i64> = error.outs.iter().filter(|p| p.fills.is_some()).map(|p| p.id).collect();
    Ok(read::automation_run_values_of(tx.conn(), run_step_id)?
        .iter()
        .any(|v| v.direction == AutomationPortDirection::Out && filled.contains(&v.port_id)))
}

/// Write one produced value down on its output, replacing whatever stood on the same one.
fn put(
    tx: &WriteTx<'_>,
    run_step: &AutomationRunStep,
    port: &RunDefPort,
    exit: &RunDefExit,
    produced: Produced<'_>,
) -> Result<AutomationRunValue> {
    let (value, attachment_id, task_id) = match (port.kind, produced) {
        (AutomationPortKind::Value, Produced::Value(v)) => (Some(v.to_string()), None, None),
        (AutomationPortKind::File, Produced::File(id)) => {
            let held = read::attachment(tx.conn(), id)?
                .ok_or_else(|| not_found("attachment", id))?;
            if held.target_type != AttachmentTarget::AutomationRunStep
                || held.target_id != run_step.id
            {
                return Err(Error::invalid(format!(
                    "attachment '{id}' does not hang off this step execution — attach the file to it \
                     first, then hand it on"
                )));
            }
            (None, Some(id), None)
        }
        (AutomationPortKind::TaskTake | AutomationPortKind::TaskMake, Produced::Task(id)) => {
            (None, None, Some(id))
        }
        (kind, _) => {
            return Err(Error::invalid(format!(
                "'{}' hands on a {}, and what was put down is not one",
                port.name,
                kind.as_str()
            )))
        }
    };
    for standing in read::automation_run_values_of(tx.conn(), run_step.id)? {
        if standing.direction == AutomationPortDirection::Out && standing.port_id == port.id {
            tx.delete_record("automation_run_value", standing.id)?;
        }
    }
    let now = Timestamp::now();
    let written = AutomationRunValue {
        id: read::next_id(tx.conn(), "automation_run_value")?,
        run_step_id: run_step.id,
        direction: AutomationPortDirection::Out,
        exit_id: Some(exit.id),
        port_id: port.id,
        kind: port.kind,
        value,
        attachment_id,
        task_id,
        from_run_step_id: None,
        created_at: now,
        updated_at: now,
    };
    emit_create(tx, record::automation_run_value(&written))?;
    Ok(written)
}

/// **A task a step hands on is one of the run's project**, checked here rather than by whichever side
/// the step spoke through: the CLI, a built-in and a screen all reach [`take`] and [`out`], and a check
/// on one of them alone would let the others hand on a task from another project.
///
/// A task filed in no project is let through. It belongs to no other project, and a test run hands on
/// ones made up there ([`super::automation_rehearse`]), so no axis a project requires holds their
/// creation.
fn in_the_runs_project(tx: &WriteTx<'_>, run_step: &AutomationRunStep, task_id: i64) -> Result<()> {
    let run = read::automation_run(tx.conn(), run_step.run_id)?
        .ok_or_else(|| not_found("run", run_step.run_id))?;
    match read::task_project_id(tx.conn(), task_id)? {
        Some(project) if project != run.project_id => Err(Error::invalid(format!(
            "task '{task_id}' is filed in another project than the one this run was launched from — a \
             step hands on only tasks of its own run's project"
        ))),
        _ => Ok(()),
    }
}

// ───────────────────────── done ─────────────────────────

/// **The step is finished**: it names the way out it took, hands its report over, and the run reads the
/// picture to see what comes next.
///
/// **The way out is named by its id** (`AMB-D-961`), as the step's version keys it — the done one
/// included, which can also be said by leaving `--exit` off. An id the step does not declare is refused
/// before anything is written, naming the ones it does: the way out is the condition the picture reads
/// to pick what comes next, so one nobody drew cannot be walked, and reading it as the error one
/// stopped the run for a person over a slip of the pen (`AMB-T-5385`). The step stays running and the
/// agent types it again from the list. The error way out is always among them.
///
/// **A report is owed.** The one step that owes none is the one that went looking for a task and found
/// none: there was nothing to report on. That step's stretch is taken back down with it, which is what
/// leaves `run_task_id` empty for exactly the case the schema describes.
///
/// **What is refused is a missing required output**, named, before anything is written — a step that
/// said it was done while the thing it was built to hand on is absent has not finished, and letting the
/// run walk on would starve the next step at a distance from the cause. The outputs Amenbo fills on the
/// error way out are never required, so a failure that leaves one empty is not held up by it.
///
/// **A step that leaves by the error way out hands on how it fell over** (`AMB-D-1234`): where the
/// caller has not put it down already ([`failed`]), it is [`FailureKind::Other`], for the reason the
/// report gives.
pub fn done(
    tx: &WriteTx<'_>,
    run_step_id: i64,
    exit_id: Option<i64>,
    report: &str,
) -> Result<Next> {
    let run_step = live_execution(tx, run_step_id)?;
    let def = def_of(tx, &run_step)?;
    let exits = exits_of(&def)?;
    let stretch = match run_step.run_task_id {
        Some(id) => read::automation_run_task(tx.conn(), id)?,
        None => None,
    };
    let took_a_task = stretch.as_ref().is_some_and(|s| s.task_id.is_some());

    // The way out, as the step's version declares it: by its id, or — left unsaid — the done one.
    let Some(taken) = exits.iter().find(|e| match exit_id {
        Some(id) => e.id == id,
        None => e.name == DONE_EXIT,
    }) else {
        return Err(undeclared(&def.name, exit_id, &exits));
    };

    if report.trim().is_empty() && took_a_task {
        return Err(Error::invalid(
            "a step owes a report of what it did — only one that went looking for a task and found \
             none has nothing to report on",
        ));
    }

    let produced = read::automation_run_values_of(tx.conn(), run_step.id)?;
    let missing: Vec<String> = taken
        .outs
        .iter()
        .filter(|p| p.required)
        .filter(|p| {
            !produced
                .iter()
                .any(|v| v.direction == AutomationPortDirection::Out && v.port_id == p.id)
        })
        .map(|p| format!("{} ({})", p.id, p.name))
        .collect();
    if !missing.is_empty() {
        return Err(Error::invalid(format!(
            "step '{}' has not handed on what leaving through {} requires: {}",
            def.name,
            named(&taken.name),
            missing.join(", "),
        )));
    }

    // **A step that leaves by the error way out hands on how it fell over** (`AMB-D-1234`). Where the
    // caller has not said it more closely — an agent that chose the error way out, a test run, a stop — it
    // is the other kind, for the reason the report gives.
    if taken.name == ERROR_EXIT && !said_how_it_failed(tx, run_step.id, taken)? {
        failed(tx, &run_step, &exits, &Failure::new(FailureKind::Other, report.trim()))?;
    }

    // A step or a person can close the task while the run is on it; a closed task is read by nobody,
    // so the report stays on the run's history alone, and the history says so (`AMB-D-963`).
    let owed_to = stretch
        .as_ref()
        .and_then(|s| s.task_id)
        .filter(|_| def.report_to_task && !report.trim().is_empty());
    let withheld = match owed_to {
        Some(task_id) => crate::ops::comment::task_closed(tx, task_id)?,
        None => false,
    };

    let now = Timestamp::now();
    let mut ended = run_step.clone();
    ended.exit_id = Some(taken.id);
    ended.report = report.to_string();
    ended.report_withheld = withheld;
    ended.status = AutomationRunStepStatus::Done;
    ended.ended_at = Some(now);
    ended.updated_at = now;
    crate::ops::emit_update(
        tx,
        record::automation_run_step(&run_step),
        record::automation_run_step(&ended),
    )?;
    // A clean-room step's room goes once the step has left by its way out (`AMB-D-1226`), after the
    // operation commits.
    tx.let_room_go(&ended.room);

    if let Some(task_id) = owed_to.filter(|_| !withheld) {
        crate::ops::comment::add_report_comment(tx, task_id, ActorKind::Ai, report, ended.id)?;
    }
    // Only the step that went looking for a task can have found none. A stretch whose task was deleted
    // under the run reads as about nothing too, yet the steps that walked it did, and the run log is
    // written per stretch.
    let took_one_here = produced
        .iter()
        .any(|v| v.direction == AutomationPortDirection::Out && v.kind == AutomationPortKind::TaskTake);
    if !took_a_task && !took_one_here && super::automation_step::takes_a_fresh_task(&def, &exits)? {
        no_task_after_all(tx, &ended, stretch.as_ref(), now)?;
    }
    whats_next(tx, &def, &ended, taken.id)
}

/// The refusal of a way out the step does not declare, carrying the ones it does as they are typed, so
/// the agent can say it again from here rather than go and look.
fn undeclared(step: &str, said: Option<i64>, exits: &[RunDefExit]) -> Error {
    let said = match said {
        Some(id) => format!("--exit {id}"),
        None => format!("called '{DONE_EXIT}' (--exit left off)"),
    };
    let ways: Vec<String> = exits
        .iter()
        .map(|e| {
            let what = match e.name.as_str() {
                ERROR_EXIT => "the error way out, for a step that could not finish".to_string(),
                name => format!("\"{name}\""),
            };
            format!("--exit {} ({what})", e.id)
        })
        .collect();
    Error::invalid(format!(
        "step '{step}' does not declare a way out {said}, so nothing was recorded and the step is still \
         running. Finish it again with one it declares: {}",
        ways.join("; "),
    ))
}

/// A step that went looking for a task and found none leaves no stretch behind it. The row was raised
/// when the step opened, before anything could know whether a task would turn up; with none, it is a
/// stretch of a run about nothing, and the schema says such an execution carries no stretch at all.
fn no_task_after_all(
    tx: &WriteTx<'_>,
    ended: &AutomationRunStep,
    stretch: Option<&AutomationRunTask>,
    now: Timestamp,
) -> Result<()> {
    let Some(stretch) = stretch else { return Ok(()) };
    let mut loose = ended.clone();
    loose.run_task_id = None;
    loose.updated_at = now;
    crate::ops::emit_update(
        tx,
        record::automation_run_step(ended),
        record::automation_run_step(&loose),
    )?;
    // Only where this execution was the whole of it: a stretch several steps walked is a record of
    // those steps, whether or not a task was ever named.
    let walked = read::automation_run_steps_of_task(tx.conn(), stretch.id)?;
    if walked.iter().all(|s| s.id == ended.id) {
        tx.delete_record("automation_run_task", stretch.id)?;
    }
    Ok(())
}

/// Say what happens after the way out that was taken, as the step's version says.
///
/// **The line is read off the version** (`AMB-D-961`): what follows each way out is resolved across
/// the action's edge where the line inside returns to one of the action's ways out
/// ([`automation_run::onward`]). A run under way reads no picture but the saved version it points at.
///
/// **A way out nothing decides stops the run.** The launch check refuses an automation with one, so
/// reaching this means a run carried in from before a launch resolved the lines — and walking on from
/// a way out that says nothing would be the run choosing for itself.
///
/// **A pause that was asked for is answered here and nowhere else**, because this is the one moment a
/// step is known to have finished — and it takes hold only where the line leaves the action
/// ([`leaves_the_action`], `AMB-D-1002`), so a run pauses between actions and never inside one. It is
/// read last of all: a picture that has run out is over, and pausing a run that has ended would leave
/// one nobody could pick up again.
///
/// **The end of the picture is the end of one round, where the run goes round** — one task a round, its
/// entry taking the next ([`round_over`]). Anywhere else it is the end of the run.
fn whats_next(
    tx: &WriteTx<'_>,
    def: &AutomationRunDef,
    ended: &AutomationRunStep,
    taken: i64,
) -> Result<Next> {
    let conn = tx.conn();
    let run = read::automation_run(conn, def.run_id)?.ok_or_else(|| not_found("run", def.run_id))?;
    match automation_run::onward(conn, def, Some(taken))? {
        Onward::Done => match automation_run::goes_round(conn, run.id, ended)? {
            true => round_over(tx, run),
            false => Ok(Next::Closed(automation_stop::ended(tx, run, Ending::Completed)?)),
        },
        // The way out halts the run, and the round is filed as a failure: an ending the author of the
        // picture chose, or an error way out nobody drew a line from.
        Onward::Halt => Ok(Next::Halted(run_failed(tx, run, AutomationStoppedReason::Halted)?)),
        // Nothing says what follows the way out — or it leads somewhere the version the run points at
        // does not hold, such as a placement added after the launch. The run will not read the draft,
        // so there is nowhere to go.
        Onward::Nowhere => Ok(Next::Halted(run_failed(tx, run, AutomationStoppedReason::NoWayOn)?)),
        Onward::Go { def: next, line } => {
            if over_its_turns(tx, def, ended, &line)? {
                return Ok(Next::Halted(run_failed(tx, run, AutomationStoppedReason::MaxTimes)?));
            }
            if run.pause_requested && leaves_the_action(&line) {
                return Ok(Next::Paused(automation_stop::settle(tx, run, AutomationPauseKind::EndOfAction)?));
            }
            Ok(Next::Step(next))
        }
    }
}

/// **One round is over, and the run goes round again at its entry** — the end of the picture reached by
/// a run whose entry takes a task, with the task it took closed ([`automation_run::goes_round`]). A
/// round that reaches the end with its task still in progress does not come here: it ends the run, and
/// [`automation_stop::ended`] fails it with [`AutomationStoppedReason::LeftTaskOpen`] (`AMB-D-967`).
///
/// - **The round's stretch ends here**, so the run holds no task between two rounds.
/// - **A pause asked for takes hold here** as the pause before the next task: the run holds no task, so
///   picking it up points it at the newest saved version ([`automation_stop::resume`]). So does a person
///   having stopped the automation ([`crate::model::Automation::stopped`]): the next round is not
///   started.
/// - **Otherwise the next step is where the round of the run's seat starts, on the version it points
///   at** ([`automation_run::entry_def`]). Nothing is moved here: what has been saved since is taken
///   up as that step is about to be opened
///   ([`automation_run::take_up_newer`]), so a newer definition starts with the next round and never
///   in the middle of one (`AMB-D-1015`).
fn round_over(tx: &WriteTx<'_>, run: AutomationRun) -> Result<Next> {
    let conn = tx.conn();
    let stretch = read::automation_run_task_last(conn, run.id)?;
    automation_stop::close_stretch(tx, stretch.as_ref(), Timestamp::now(), None, None)?;
    if run.pause_requested || run.pause_before_next_task || automation_stop::automation_stopped(conn, &run)? {
        return Ok(Next::Paused(automation_stop::settle(tx, run, AutomationPauseKind::BeforeNextTask)?));
    }
    match automation_run::entry_def(conn, run.id)? {
        Some(entry) => Ok(Next::Step(Box::new(entry))),
        None => Ok(Next::Halted(run_failed(tx, run, AutomationStoppedReason::NoWayOn)?)),
    }
}

/// **Whether a line leaves the action the step belongs to** — the one place a pause takes hold
/// (`AMB-D-1002`). A line on the automation's picture goes from one placement to the next; a line
/// inside the action goes on to another step of the same one, and pausing there would stop the action
/// half done.
fn leaves_the_action(line: &RunDefLine) -> bool {
    line.picture == AutomationPictureOwner::Automation
}

/// Fail the run, through the one cleanup every ending goes through
/// ([`super::automation_stop::ended`]).
fn run_failed(tx: &WriteTx<'_>, run: AutomationRun, reason: AutomationStoppedReason) -> Result<Ended> {
    automation_stop::ended(tx, run, Ending::Failed(reason))
}

/// **Has this way back been taken as often as it is allowed to be?**
///
/// What is counted is this edge, within this stretch of the run: how many times the spot it leaves
/// from has already reported that way out for the task under way. The count starts again at every
/// task, because the limit is there to catch a review that never converges on one piece of work rather
/// than to cap how much work a run may do.
///
/// **The spot is the one the edge is drawn from.** A line inside an action leaves one of its steps, and
/// is counted on that step within the placement the run is walking — the same action placed twice is
/// two loops, not one. A line on the automation leaves a placement by one of the action's ways out, and
/// is counted on every step of that placement that returned to it.
///
/// An edge with no limit is never over its turns — which is the right answer for one leading into a
/// spot that takes a fresh task, since that edge is walked once per task by design
/// ([`crate::model::AutomationEdge::max_times`]). **Nor is a line that went down** when the run was
/// launched: a version keeps a limit on a way back alone ([`crate::ops::automation::lines_back`]).
///
/// The execution that has just reported is counted with the rest: it is already stamped `done` and
/// carrying its way out by the time this is asked, so the count is how many times the edge would have
/// been taken including this one.
///
/// **Everything is read off the versions the steps ran on** (`AMB-D-961`): the line as the version holds
/// it, and which of the action's ways out each step's way out returned to ([`RunDefExit::returns_to`]).
fn over_its_turns(
    tx: &WriteTx<'_>,
    from: &AutomationRunDef,
    ended: &AutomationRunStep,
    edge: &RunDefLine,
) -> Result<bool> {
    let Some(limit) = edge.max_times else { return Ok(false) };
    // A step that went looking for a task and found none left no stretch behind it, and a per-task
    // limit has nothing to count against.
    let Some(stretch) = ended.run_task_id else { return Ok(false) };
    let conn = tx.conn();
    let mut taken = 0;
    let walked = read::automation_run_steps_of_task(conn, stretch)?;
    let Some(run) = read::automation_run(conn, ended.run_id)? else { return Ok(false) };
    let defs = crate::ops::automation_run::defs_named(conn, &run, &walked)?;
    for step in &walked {
        let Some(def) = defs.get(&step.def_key()) else { continue };
        let Some(step_id) = def.step_id else { continue };
        let took_it = match edge.picture {
            AutomationPictureOwner::Action => {
                def.placement_id == from.placement_id
                    && step_id == edge.from_id
                    && step.exit_id == Some(edge.exit_id)
            }
            AutomationPictureOwner::Automation => {
                def.placement_id == Some(edge.from_id)
                    && match step.exit_id {
                        Some(exit) => {
                            exits_of(def)?.iter().find(|e| e.id == exit).and_then(|e| e.returns_to)
                                == Some(edge.exit_id)
                        }
                        None => false,
                    }
            }
        };
        if took_it {
            taken += 1;
        }
    }
    Ok(taken > limit)
}

/// How a way out is spoken of in a sentence: by its name, and the error one as what it is.
fn named(exit: &str) -> String {
    match exit {
        ERROR_EXIT => "the error way out".to_string(),
        name => format!("\"{name}\""),
    }
}

// ───────────────────────── a clean room's files ─────────────────────────

/// **What came of putting a clean-room step's files down in its room, written down** (`AMB-D-1226`)
/// ([`crate::ops::automation_room::Room::place`]).
///
/// **Where a file the step reads was not there, the step leaves by the error way out**, and no agent is
/// started on it: the report names each file that was not, by its name and where it was looked for, and
/// the answer is what the run does next, as [`done`]'s is. A file marked optional is never missed. It is
/// handed on as [`FailureKind::NotStarted`] on the outputs Amenbo fills ([`failed`], `AMB-D-1234`).
///
/// **Otherwise each file put down is kept on the execution** ([`AutomationRunStep::placed`]): the name
/// the step declared it under and the path inside the room it was put down at, and for a file to read, where it
/// was read from and what it held, attached to this execution — or that it was put down empty. What an
/// input held is its own record's already. The answer is `None`: the step goes on to start its agent.
///
/// `kept` is what each file to read held, in the order of [`Placing::placed`], already in the blob store
/// — put there before the transaction, as an attachment's bytes always are
/// ([`crate::ops::attachment`]). `None` where nothing is kept.
///
/// [`Placing::placed`]: crate::ops::automation_room::Placing::placed
pub fn room_placed(
    tx: &WriteTx<'_>,
    run_step_id: i64,
    placing: &crate::ops::automation_room::Placing,
    kept: &[Option<crate::blob::BlobRef>],
) -> Result<Option<Next>> {
    use crate::ops::automation_room::RoomSource;
    let run_step = live_execution(tx, run_step_id)?;
    if !placing.missing.is_empty() {
        let def = def_of(tx, &run_step)?;
        let exits = exits_of(&def)?;
        let error = error_exit(&exits)?;
        let missed: Vec<String> = placing
            .missing
            .iter()
            .map(|m| format!("\"{}\" ({}: {})", m.name, m.path, m.why))
            .collect();
        let report = format!("a file the step reads is not there, so no agent was started: {}", missed.join(", "));
        failed(tx, &run_step, &exits, &Failure::new(FailureKind::NotStarted, report.as_str()))?;
        return done(tx, run_step_id, Some(error.id), &report).map(Some);
    }
    let mut placed = Vec::with_capacity(placing.placed.len());
    for (n, one) in placing.placed.iter().enumerate() {
        let file = &one.file;
        let mut entry = crate::model::PlacedFile {
            name: file.name.clone(),
            placed_as: file.placed_as.clone(),
            port_id: None,
            file_id: None,
            path: None,
            attachment_id: None,
            emptied: one.emptied(),
        };
        match &file.from {
            RoomSource::Text { port_id, .. } | RoomSource::Blob { port_id, .. } => entry.port_id = Some(*port_id),
            RoomSource::Read { file_id, path, .. } => {
                entry.file_id = Some(*file_id);
                entry.path = Some(path.clone());
                if let Some(blob) = kept.get(n).and_then(Option::as_ref) {
                    let name = std::path::Path::new(path)
                        .file_name()
                        .map(|own| own.to_string_lossy().into_owned())
                        .unwrap_or_else(|| file.placed_as.clone());
                    let held = crate::ops::attachment::add_blob(
                        tx,
                        AttachmentTarget::AutomationRunStep,
                        run_step.id,
                        &blob.hash,
                        &name,
                        crate::blob::mime_from_filename(&name),
                        i64::try_from(blob.size_bytes).unwrap_or(i64::MAX),
                        ActorKind::Ai,
                    )?;
                    entry.attachment_id = Some(held.id);
                }
            }
        }
        placed.push(entry);
    }
    let mut after = run_step.clone();
    after.placed = serde_json::to_string(&placed).map_err(Error::from)?;
    after.updated_at = Timestamp::now();
    crate::ops::emit_update(tx, record::automation_run_step(&run_step), record::automation_run_step(&after))?;
    Ok(None)
}

// ───────────────────────── a script's run ─────────────────────────

/// The version of `output.json` this reads.
const OUTPUT_VERSION: u64 = 1;

/// **What a script step's program came to, checked against the step and written down**
/// (`AMB-D-1016`): the end of what it printed, then the way out `output.json` names, the outputs it
/// lists under it, and its report — the way out ending the step as [`done`] ends an agent's.
///
/// **Anything that does not hold leaves by the error way out**, the report saying why: a program that
/// could not be started, ran past its timeout, ended other than with exit code 0, wrote no
/// `output.json` or one that is not JSON in the shape `{"version":1,"exit":…,"outs":{…},"report":…}`,
/// named a way out the step does not declare, or left out an output that way out requires. Nothing it
/// listed is put down then: an output is checked whole before any is written. What is put down is how it
/// fell over, on the outputs Amenbo fills on the error way out ([`failed`], `AMB-D-1234`): one of
/// [`FailureKind::NotStarted`], [`FailureKind::TimedOut`], [`FailureKind::ExitCode`] and
/// [`FailureKind::BadOutput`], or [`FailureKind::Other`] for a program stopped before it ended.
///
/// `output.json` names a way out and its outputs by name, the way the step was built, and they are
/// matched to the step as the run reads it here (`AMB-D-961`). A value is a string; a file is the name of
/// one the program left beside `output.json`, attached to this execution; a task is its `AMB-T-<n>`.
/// An output the way out does not declare is not read. A report left out or blank is said for it: a
/// step owes one.
///
/// `kept` is each file the program left, already in the blob store by its name — put there before the
/// transaction, as an attachment's bytes always are ([`crate::ops::attachment`]).
pub fn script_ran(
    tx: &WriteTx<'_>,
    run_step_id: i64,
    ran: &crate::ops::automation_script::Ran,
    kept: &[(String, crate::blob::BlobRef)],
) -> Result<Next> {
    let run_step = live_execution(tx, run_step_id)?;
    let def = def_of(tx, &run_step)?;
    let exits = exits_of(&def)?;
    let mut tailed = run_step.clone();
    tailed.output_tail = ran.output_tail.clone();
    tailed.updated_at = Timestamp::now();
    crate::ops::emit_update(tx, record::automation_run_step(&run_step), record::automation_run_step(&tailed))?;

    let (exit_id, report) = match left_by(tx, &tailed, &def, &exits, ran, kept) {
        Ok(left) => {
            hand_on(tx, &tailed, left.exit, &left.outs)?;
            (left.exit.id, left.report)
        }
        Err(failure) => {
            failed(tx, &tailed, &exits, &failure)?;
            (error_exit(&exits)?.id, failure.reason)
        }
    };
    done(tx, run_step_id, Some(exit_id), &report)
}

/// What a script step left by [`script_lost`] says for itself.
pub const SCRIPT_LOST: &str =
    "nothing was waiting for the program any more, and what it came to was not kept";

/// **The script step this run stands on, while it is still under way** — the last step of a running
/// run, `running`, and a script. `None` for any other: a run between two steps or not running, an
/// agent's step, a built-in — the one that waits stands `running` with nothing running it, and that is
/// its right shape (`AMB-D-983`).
///
/// Read by the watch, which records what the program came to where the thread that waited for it is
/// gone (`AMB-D-1237`).
pub fn script_under_way(conn: &Connection, run_id: i64) -> Result<Option<AutomationRunStep>> {
    let running =
        read::automation_run(conn, run_id)?.is_some_and(|run| run.status == crate::model::AutomationRunStatus::Running);
    if !running {
        return Ok(None);
    }
    let Some(last) = read::automation_run_steps_of(conn, run_id)?.pop() else {
        return Ok(None);
    };
    if last.status != AutomationRunStepStatus::Running {
        return Ok(None);
    }
    let script = automation_run::def_of(conn, &last)?.is_some_and(|def| def.script.is_some());
    Ok(script.then_some(last))
}

/// **A script step whose program nobody is waiting for any more, and of which nothing was kept**: it
/// leaves by the error way out, saying so ([`SCRIPT_LOST`]), with [`FailureKind::Other`] put down as
/// how it fell over (`AMB-D-1234`) — the end the thread that waited for it would have written had the
/// program been stopped.
///
/// Only a script step still under way is ended; any other is refused.
pub fn script_lost(tx: &WriteTx<'_>, run_step_id: i64) -> Result<Next> {
    let run_step = live_execution(tx, run_step_id)?;
    let def = def_of(tx, &run_step)?;
    if def.script.is_none() {
        return Err(Error::invalid(format!("step execution '{run_step_id}' is not a script's")));
    }
    let exits = exits_of(&def)?;
    let failure = Failure::new(FailureKind::Other, SCRIPT_LOST);
    failed(tx, &run_step, &exits, &failure)?;
    done(tx, run_step_id, Some(error_exit(&exits)?.id), &failure.reason)
}

/// The error way out every step carries.
fn error_exit(exits: &[RunDefExit]) -> Result<&RunDefExit> {
    exits.iter().find(|e| e.name == ERROR_EXIT).ok_or_else(|| Error::invalid("the step carries no error way out"))
}

/// **Put down each output a program or an agent left**, once all of them have held: a file attached to
/// this execution under its name first.
fn hand_on(tx: &WriteTx<'_>, run_step: &AutomationRunStep, exit: &RunDefExit, outs: &[(&RunDefPort, Listed)]) -> Result<()> {
    for (port, what) in outs {
        let produced = match what {
            Listed::Value(value) => Produced::Value(value),
            Listed::File { name, blob } => {
                let size = i64::try_from(blob.size_bytes).unwrap_or(i64::MAX);
                let held = crate::ops::attachment::add_blob(
                    tx,
                    AttachmentTarget::AutomationRunStep,
                    run_step.id,
                    &blob.hash,
                    name,
                    crate::blob::mime_from_filename(name),
                    size,
                    ActorKind::Ai,
                )?;
                Produced::File(held.id)
            }
            Listed::Task(id) => Produced::Task(*id),
        };
        put(tx, run_step, port, exit, produced)?;
    }
    Ok(())
}

/// What `output.json` was found to say, once it has held.
struct Left<'a> {
    exit: &'a RunDefExit,
    outs: Vec<(&'a RunDefPort, Listed)>,
    report: String,
}

/// One output as `output.json` listed it, read as its port's kind.
enum Listed {
    Value(String),
    File { name: String, blob: crate::blob::BlobRef },
    Task(i64),
}

/// **Read what the program came to against the step**, or say how it does not hold — the kind of
/// failure the error way out hands on, and the sentence it is reported with.
///
/// An output Amenbo fills on the error way out is not read from `output.json`: it is the run's to write
/// ([`failed`]).
fn left_by<'a>(
    tx: &WriteTx<'_>,
    run_step: &AutomationRunStep,
    def: &AutomationRunDef,
    exits: &'a [RunDefExit],
    ran: &crate::ops::automation_script::Ran,
    kept: &[(String, crate::blob::BlobRef)],
) -> std::result::Result<Left<'a>, Failure> {
    use crate::ops::automation_script::Ended as Came;
    let output = match &ran.ended {
        Came::NotStarted(why) => {
            return Err(Failure::new(FailureKind::NotStarted, format!("the program could not be started: {why}")))
        }
        Came::TimedOut => {
            let minutes = def.script.as_ref().map_or(0, |s| s.timeout_minutes);
            return Err(Failure::new(
                FailureKind::TimedOut,
                format!("the program was still running after {minutes} minutes, and was stopped"),
            ));
        }
        Came::Stopped => return Err(Failure::new(FailureKind::Other, "the program was stopped before it ended")),
        Came::Failed(status) => {
            return Err(Failure::new(
                FailureKind::ExitCode,
                match status.code() {
                    Some(code) => format!("the program ended with exit code {code}"),
                    None => format!("the program ended without an exit code ({status})"),
                },
            ))
        }
        Came::NoOutput => {
            return Err(Failure::new(
                FailureKind::BadOutput,
                "the program ended with exit code 0 and wrote no output.json",
            ))
        }
        Came::NotJson(why) => return Err(Failure::new(FailureKind::BadOutput, format!("output.json is not JSON: {why}"))),
        Came::Wrote { output, .. } => output,
    };
    read_output(tx, run_step, exits, output, kept).map_err(|why| Failure::new(FailureKind::BadOutput, why))
}

/// **Read the `output.json` a program wrote against the step**, or say why it does not hold.
fn read_output<'a>(
    tx: &WriteTx<'_>,
    run_step: &AutomationRunStep,
    exits: &'a [RunDefExit],
    output: &serde_json::Value,
    kept: &[(String, crate::blob::BlobRef)],
) -> std::result::Result<Left<'a>, String> {
    let unshaped = |what: &str| format!("output.json is not in the shape {{\"version\":1,\"exit\":…}}: {what}");
    if output.get("version").and_then(|v| v.as_u64()) != Some(OUTPUT_VERSION) {
        return Err(unshaped("\"version\" is not 1"));
    }
    let Some(exit) = output.get("exit").and_then(|v| v.as_str()) else {
        return Err(unshaped("\"exit\" is not a string"));
    };
    let outs = match output.get("outs") {
        None | Some(serde_json::Value::Null) => serde_json::Map::new(),
        Some(serde_json::Value::Object(outs)) => outs.clone(),
        Some(_) => return Err(unshaped("\"outs\" is not an object")),
    };
    let report = match output.get("report") {
        None | Some(serde_json::Value::Null) => String::new(),
        Some(serde_json::Value::String(report)) => report.clone(),
        Some(_) => return Err(unshaped("\"report\" is not a string")),
    };
    let Some(taken) = exits.iter().find(|e| e.name == exit) else {
        let declared: Vec<String> = exits.iter().map(|e| named(&e.name)).collect();
        return Err(format!(
            "output.json names a way out \"{exit}\" the step does not declare — the ones it does: {}",
            declared.join(", ")
        ));
    };

    let mut listed = Vec::new();
    let mut missing = Vec::new();
    for port in taken.outs.iter().filter(|p| p.fills.is_none()) {
        let Some(said) = outs.get(&port.name).filter(|v| !v.is_null()) else {
            if port.required {
                missing.push(format!("\"{}\"", port.name));
            }
            continue;
        };
        let Some(said) = said.as_str() else {
            return Err(format!("output \"{}\" is not a string", port.name));
        };
        let what = match port.kind {
            AutomationPortKind::Value => Listed::Value(said.to_string()),
            AutomationPortKind::File => {
                let name = std::path::Path::new(said)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let Some((_, blob)) = kept.iter().find(|(file, _)| *file == name) else {
                    return Err(format!(
                        "output \"{}\" names a file \"{said}\" the program did not leave beside output.json",
                        port.name
                    ));
                };
                Listed::File { name, blob: blob.clone() }
            }
            AutomationPortKind::TaskMake => {
                let Ok(id) = crate::idref::strip(crate::idref::RefKind::Task, said).parse::<i64>() else {
                    return Err(format!("output \"{}\" is not a task (AMB-T-<n>): \"{said}\"", port.name));
                };
                let found = read::task(tx.conn(), id).map_err(|e| e.to_string())?;
                if found.is_none() {
                    return Err(format!("output \"{}\" names task AMB-T-{id}, which is not there", port.name));
                }
                in_the_runs_project(tx, run_step, id).map_err(|e| e.to_string())?;
                Listed::Task(id)
            }
            AutomationPortKind::TaskTake => {
                return Err(format!(
                    "output \"{}\" is the task the run works, which a built-in takes and a script does not",
                    port.name
                ))
            }
        };
        listed.push((port, what));
    }
    if !missing.is_empty() {
        return Err(format!(
            "output.json leaves out what leaving through {} requires: {}",
            named(&taken.name),
            missing.join(", ")
        ));
    }
    let report = match report.trim().is_empty() {
        true => format!("The script left through {}.", named(&taken.name)),
        false => report,
    };
    Ok(Left { exit: taken, outs: listed, report })
}

// ───────────────────────── a clean room's agent ─────────────────────────

/// **What a clean-room step's agent came to**, as the app saw it once it was gone: how it ended, what
/// it wrote in the file it names its way out in, where each output's file it wrote is, and the end of
/// what it printed — taken out of its room before the room is removed.
///
/// An agent stopped because its run ended is not one of these: the step was closed with its run
/// ([`super::automation_stop::ended`]), and there is no way out left to decide.
#[derive(Debug)]
pub struct RoomLeft {
    pub ended: AgentEnded,
    /// What the way-out file held, or `None` where the agent wrote none
    /// ([`crate::ops::automation_room::exit_written`]).
    pub exit_written: Option<String>,
    /// The end of what it printed to stdout and stderr, in the order it was written, without its escape
    /// sequences.
    pub output_tail: String,
    /// The name of the way-out file in the room ([`super::automation_step::RoomNames::exit`]).
    pub exit_file: String,
    /// Where each output's file it wrote is in the room, and how large
    /// ([`crate::ops::automation_room::outs_written`]), looked up with the names the step was opened
    /// with ([`super::automation_step::RoomNames::outs`]).
    pub outs: Vec<crate::ops::automation_room::OutWritten>,
    /// The step's working folder, which a file output's place to be put back at is relative to. `None`
    /// where it has none.
    pub folder: Option<std::path::PathBuf>,
}

/// How a clean-room step's agent ended.
#[derive(Debug)]
pub enum AgentEnded {
    /// It was never started. Why, in the OS's words.
    NotStarted(String),
    /// It exited, with this status.
    Exited(std::process::ExitStatus),
}

/// **What a clean-room step's agent came to, checked against the step and written down** — the end of
/// what it printed kept on the execution, the outputs of the way out it names handed on, and that way
/// out ending the step as [`done`] ends any other agent's (`AMB-D-1227`).
///
/// **A failed agent leaves by the error way out before its way-out file is read**, the report saying
/// why: it could not be started, it exited other than with 0, or the `result` line it printed last says
/// `"is_error": true` — which is how an agent that is not logged in ends, too. Where that `result` line
/// says something, the report carries it after the reason, the exit code's included. Whatever it wrote
/// in the files is not trusted then: the work it stands for did not finish (`AMB-D-1016`). How it fell
/// over is put down on the outputs Amenbo fills on the error way out ([`failed`], `AMB-D-1234`):
/// [`FailureKind::NotStarted`], [`FailureKind::ExitCode`], or [`FailureKind::Other`] for a `result` line
/// that says it failed — or the kind what it printed says its provider refused it on, a usage limit
/// with the time it lifts among them ([`agent_failed`]).
///
/// Otherwise the way out is the one the file names ([`exit_named`]), and **each output it declares is
/// read from the file the agent wrote it to**: a value as its text, the spaces and line breaks around it
/// dropped; a file attached to this execution, and copied to where the output says it is put back in
/// the working folder. **An output it requires that the agent did not write leaves by the error way
/// out**, as does an output that carries a task, or a file that cannot be put back: nothing is handed
/// on then, and nothing is put back — but [`FailureKind::BadOutput`] on the outputs Amenbo fills, as for a
/// way-out file that names no way out the step offers. Every output is checked before any file is put back.
///
/// **The report is the agent's last message** (the `result` of its last `result` line), or, where it
/// left none, a sentence naming the way out. In the report, the end of what it printed, each value
/// output and the reason it failed, **only the names Amenbo gave in the room are turned back** into
/// the names the step declared them under ([`names_turned_back`]); a path whoever built the step
/// decided stays as it is. A file output keeps what the agent wrote in it.
///
/// **A file output over the per-file limit of an attachment leaves by the error way out**, as
/// [`FailureKind::BadOutput`]; so does a value output over [`crate::ops::automation_room::VALUE_MAX`].
///
/// `kept` is what became of each of [`RoomLeft::outs`], in the same order, in the blob store — put there
/// before the transaction, as an attachment's bytes always are ([`crate::ops::automation_room::outs_kept`]).
/// `None` where the agent wrote none.
pub fn room_left(
    tx: &WriteTx<'_>,
    run_step_id: i64,
    left: &RoomLeft,
    kept: &[Option<crate::ops::automation_room::Kept>],
) -> Result<Next> {
    let run_step = live_execution(tx, run_step_id)?;
    let def = def_of(tx, &run_step)?;
    let exits = exits_of(&def)?;
    let named_back = |text: &str| names_turned_back(text, &run_step, &exits, left);
    let mut tailed = run_step.clone();
    tailed.output_tail = named_back(&left.output_tail);
    tailed.updated_at = Timestamp::now();
    crate::ops::emit_update(tx, record::automation_run_step(&run_step), record::automation_run_step(&tailed))?;

    let launch = crate::harness::find_launch(&def.agent);
    let decided = match agent_failed(left, launch) {
        Some(failure) => Err(failure),
        None => exit_named(&exits, left.exit_written.as_deref())
            .map_err(|why| Failure::new(FailureKind::BadOutput, why)),
    };
    let handed = decided.and_then(|taken| {
        let outs = room_outs(taken, left, kept).map_err(|why| Failure::new(FailureKind::BadOutput, why))?;
        put_back(taken, left).map_err(|why| Failure::new(FailureKind::BadOutput, why))?;
        let outs = outs
            .into_iter()
            .map(|(port, what)| match what {
                Listed::Value(value) => (port, Listed::Value(named_back(&value))),
                other => (port, other),
            })
            .collect::<Vec<_>>();
        Ok((taken, outs))
    });
    let (exit_id, report) = match handed {
        Ok((taken, outs)) => {
            hand_on(tx, &tailed, taken, &outs)?;
            let report = last_said(&left.output_tail).unwrap_or_else(|| format!("The clean-room step left through {}.", named(&taken.name)));
            (taken.id, report)
        }
        Err(failure) => {
            let failure = Failure { reason: named_back(&failure.reason), ..failure };
            failed(tx, &tailed, &exits, &failure)?;
            (error_exit(&exits)?.id, failure.reason)
        }
    };
    done(tx, run_step_id, Some(exit_id), &named_back(&report))
}

/// **What the agent wrote to each output of the way out it took**, read as its port's kind, or why it
/// does not hold — the sentence the error way out is reported with.
fn room_outs<'a>(
    taken: &'a RunDefExit,
    left: &RoomLeft,
    kept: &[Option<crate::ops::automation_room::Kept>],
) -> std::result::Result<Vec<(&'a RunDefPort, Listed)>, String> {
    let mut listed = Vec::new();
    let mut missing = Vec::new();
    for port in taken.outs.iter().filter(|p| p.fills.is_none()) {
        if matches!(port.kind, AutomationPortKind::TaskTake | AutomationPortKind::TaskMake) {
            return Err(format!("output \"{}\" carries a task, which a clean-room step does not hand on", port.name));
        }
        let found = left
            .outs
            .iter()
            .enumerate()
            .find(|(_, o)| (o.out.exit_id, o.out.port_id) == (taken.id, port.id))
            .and_then(|(n, o)| o.written.as_ref().map(|written| (n, o, written)));
        let Some((n, out, written)) = found else {
            if port.required {
                missing.push(format!("\"{}\"", port.name));
            }
            continue;
        };
        let what = match port.kind {
            AutomationPortKind::Value => Listed::Value(
                crate::ops::automation_room::value_written(written)
                    .map_err(|why| format!("output \"{}\" {why}", port.name))?,
            ),
            _ => match kept.get(n).and_then(Option::as_ref) {
                Some(Ok(blob)) => Listed::File { name: attached_as(port, &out.out.room), blob: blob.clone() },
                Some(Err(why)) => return Err(format!("output \"{}\" was not kept: {why}", port.name)),
                None => return Err(format!("output \"{}\" was not kept", port.name)),
            },
        };
        listed.push((port, what));
    }
    if !missing.is_empty() {
        return Err(format!(
            "the agent did not write what leaving through {} requires: {}",
            named(&taken.name),
            missing.join(", ")
        ));
    }
    Ok(listed)
}

/// **Copy each file output the agent wrote to where it is put back**, from its file in the room — which
/// is removed only once the step's transaction commits — relative to the step's working folder, making
/// the folders on the way; or say why one could not be.
fn put_back(taken: &RunDefExit, left: &RoomLeft) -> std::result::Result<(), String> {
    for port in taken.outs.iter().filter(|p| p.kind == AutomationPortKind::File) {
        let Some(place_at) = port.place_at.as_deref() else { continue };
        let Some(written) = left
            .outs
            .iter()
            .find(|o| (o.out.exit_id, o.out.port_id) == (taken.id, port.id))
            .and_then(|o| o.written.as_ref())
        else {
            continue;
        };
        let Some(folder) = left.folder.as_deref() else {
            return Err(format!("output \"{}\" cannot be put back at {place_at}: the step has no working folder", port.name));
        };
        let to = folder.join(place_at);
        let wrote = to.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::copy(&written.path, &to));
        if let Err(e) = wrote {
            return Err(format!("output \"{}\" could not be put back at {place_at}: {e}", port.name));
        }
    }
    Ok(())
}

/// **The name a file output is attached under**: the file name of where it is put back, or else the
/// output's name, with what a file name cannot hold replaced, and the extension of its file in the room.
fn attached_as(port: &RunDefPort, room: &str) -> String {
    if let Some(name) = port.place_at.as_deref().and_then(|p| std::path::Path::new(p).file_name()) {
        return name.to_string_lossy().into_owned();
    }
    let ext = std::path::Path::new(room)
        .extension()
        .map_or_else(|| ".md".to_string(), |ext| format!(".{}", ext.to_string_lossy()));
    let stem: String = port
        .name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    format!("{stem}{ext}")
}

/// What the way-out file is called once its name in the room is turned back: the step declares no
/// name for it.
const WAY_OUT_FILE: &str = "the way-out file";

/// **`text` with the names Amenbo gave in the room turned back into the names the step declared them
/// under**: the way-out file, and the file of each value output — with the room's path before it too,
/// as the agent's tool calls print it. A path whoever built the step decided — of an input, a file to
/// read or a file output — is one they chose to show the agent (`AMB-D-1225`, `AMB-D-1240`), so it is
/// left as it is; so is any other name. **A name is turned back only where it stands whole**
/// ([`name_replaced`]), so a decided path that holds one — `docs/exit.txt`, `myexit.txt` — stays whole.
fn names_turned_back(text: &str, run_step: &AutomationRunStep, exits: &[RunDefExit], left: &RoomLeft) -> String {
    let mut names = vec![(left.exit_file.clone(), WAY_OUT_FILE.to_string())];
    for out in &left.outs {
        let declared = exits
            .iter()
            .filter(|e| e.id == out.out.exit_id)
            .flat_map(|e| &e.outs)
            .find(|p| p.id == out.out.port_id && p.kind == AutomationPortKind::Value);
        if let Some(port) = declared {
            names.push((out.out.room.clone(), port.name.clone()));
        }
    }
    let room = run_step.room.trim_end_matches('/');
    let mut text = text.to_string();
    for (given, declared) in names.iter().filter(|(g, d)| !g.is_empty() && !d.is_empty()) {
        if !room.is_empty() {
            text = name_replaced(&text, &format!("{room}/{given}"), declared);
        }
        text = name_replaced(&text, given, declared);
    }
    text
}

/// **`text` with each `name` that stands whole replaced by `with`**: one with no letter, digit, `_`,
/// `-`, `.` or path separator just before it, and none of those just after it — a `.` after it counts
/// only where a letter or digit follows, so a sentence may end on the name.
fn name_replaced(text: &str, name: &str, with: &str) -> String {
    let joins = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/' | '\\');
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for (at, _) in text.match_indices(name) {
        let end = at + name.len();
        let before = text[..at].chars().next_back();
        let mut after = text[end..].chars();
        let whole = !before.is_some_and(|c| joins(c) || c == '.')
            && match after.next() {
                Some('.') => !after.next().is_some_and(|c| c.is_ascii_alphanumeric()),
                Some(c) => !joins(c),
                None => true,
            };
        if whole {
            out.push_str(&text[from..at]);
            out.push_str(with);
            from = end;
        }
    }
    out.push_str(&text[from..]);
    out
}

/// **Why the agent failed**, or `None` where it exited with 0 and its last `result` line, if it printed
/// one, is not an error.
///
/// Where it exited other than with 0, or its last `result` line is an error, what that line says is put
/// after the reason (`the agent ended with exit code 1: …`), so the report tells why it fell. **The kind
/// is the one what it printed says it was refused on, where its provider's row reads one**
/// ([`crate::harness::failure_in`]) — a usage limit, with the time it lifts — and otherwise
/// [`FailureKind::ExitCode`] or [`FailureKind::Other`]. An agent that was never started printed nothing
/// to read.
fn agent_failed(left: &RoomLeft, launch: Option<&crate::harness::Launch>) -> Option<Failure> {
    let with_said = |why: String| match last_said(&left.output_tail) {
        Some(said) => format!("{why}: {said}"),
        None => why,
    };
    let refused = |otherwise: FailureKind, reason: String| {
        match launch.and_then(|launch| crate::harness::failure_in(launch, &left.output_tail)) {
            Some((kind, until)) => Failure { kind, reason, until },
            None => Failure::new(otherwise, reason),
        }
    };
    match &left.ended {
        AgentEnded::NotStarted(why) => {
            return Some(Failure::new(FailureKind::NotStarted, format!("the agent could not be started: {why}")))
        }
        AgentEnded::Exited(status) if !status.success() => {
            return Some(refused(
                FailureKind::ExitCode,
                with_said(match status.code() {
                    Some(code) => format!("the agent ended with exit code {code}"),
                    None => format!("the agent ended without an exit code ({status})"),
                }),
            ))
        }
        AgentEnded::Exited(_) => {}
    }
    let result = last_result(&left.output_tail)?;
    if result.get("is_error").and_then(serde_json::Value::as_bool) != Some(true) {
        return None;
    }
    Some(refused(FailureKind::Other, with_said("the agent ended with an error".to_string())))
}

/// What the agent's last `result` line says (its `result`, the spaces and line breaks around it
/// dropped), or `None` where it printed none or that says nothing.
fn last_said(tail: &str) -> Option<String> {
    let result = last_result(tail)?;
    let said = result.get("result").and_then(serde_json::Value::as_str)?.trim();
    (!said.is_empty()).then(|| said.to_string())
}

/// The last `{"type":"result",…}` line the agent printed, where the end of what it printed still holds
/// one whole.
fn last_result(tail: &str) -> Option<serde_json::Value> {
    tail.lines().rev().find_map(|line| {
        let value: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
        (value.get("type").and_then(serde_json::Value::as_str) == Some("result")).then_some(value)
    })
}

/// **The way out a clean-room step's way-out file names**, or why it names none — the sentence the error
/// way out is reported with.
///
/// - **No file is the done way out** ([`DONE_EXIT`]): an agent that finished without choosing has
///   nothing to say but that it finished.
/// - **Only the spaces and line breaks around it are dropped**, and what is left has to be a way out's
///   name exactly — no quotes, no other case. What is left being empty is an error.
/// - **The error way out is never named this way**: the agent is not told of it (`AMB-D-1229`), so a
///   `*` in the file is a word like any other.
///
/// Where the file names no way out, the report carries what it held as it was written.
pub fn exit_named<'a>(exits: &'a [RunDefExit], written: Option<&str>) -> std::result::Result<&'a RunDefExit, String> {
    let offered = || exits.iter().filter(|e| e.name != ERROR_EXIT);
    let Some(written) = written else {
        return offered()
            .find(|e| e.name == DONE_EXIT)
            .ok_or_else(|| "the agent wrote no way out, and the step declares no done way out".to_string());
    };
    let name = written.trim();
    if name.is_empty() {
        return Err("the agent left its way-out file empty".to_string());
    }
    offered().find(|e| e.name == name).ok_or_else(|| {
        let declared: Vec<String> = offered().map(|e| named(&e.name)).collect();
        format!(
            "the agent wrote a way out the step does not declare — the ones it does: {}. What it wrote:\n{written}",
            declared.join(", ")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        Automation, AutomationAction, AutomationPictureOwner, AutomationPlacement,
    };
    use crate::ops::automation::{self, EdgeTarget, NewAutomation};
    use crate::ops::automation_run::{launch_past_the_task_checks as launch, Launcher};
    use crate::ops::automation_step::{Opened, Opening};
    use crate::ops::test_support::open;
    use crate::ops::test_support::{
        mk_exit, mk_in, mk_out, mk_placed, mk_project, out_port, way_out, with_tx,
    };

    /// The picture these tests walk: a spot that takes a task and hands a note on through "found", and
    /// a second spot wired to read it. Both ways out of both are decided, so it launches.
    struct Picture {
        automation: Automation,
        project: i64,
        first_action: AutomationAction,
        first: AutomationPlacement,
        second: AutomationPlacement,
    }

    fn picture(tx: &WriteTx<'_>, note_required: bool) -> Picture {
        let project = mk_project(tx, "amenbo");
        let automation = automation::add(
            tx,
            project,
            NewAutomation { name: "1件やりきる".into(), notes: String::new(), failures_to: Some(crate::model::FailuresTo::Human) },
        )
        .expect("add automation");
        let (first_action, first) = mk_placed(tx, &automation, "調べる", "look at it", "claude");
        let (second_action, second) = mk_placed(tx, &automation, "直す", "fix it", "claude");

        mk_exit(tx, &first_action, "found");
        mk_out(tx, &first_action, Some("found"), "タスク", AutomationPortKind::TaskTake, true);
        mk_out(tx, &first_action, Some("found"), "note", AutomationPortKind::Value, note_required);
        mk_in(tx, &second_action, "note", AutomationPortKind::Value, false);
        automation::wire_add(
            tx,
            AutomationPictureOwner::Automation,
            first.id,
            Some("found"),
            "note",
            second.id,
            "note",
        )
        .expect("wire");

        let on = AutomationPictureOwner::Automation;
        automation::edge_add(tx, on, first.id, Some("found"), EdgeTarget::Go(second.id), None)
            .expect("onward");
        automation::edge_add(tx, on, first.id, None, EdgeTarget::Done, None).expect("closes");
        automation::edge_add(tx, on, first.id, Some(ERROR_EXIT), EdgeTarget::Halt, None)
            .expect("error");
        automation::edge_add(tx, on, second.id, None, EdgeTarget::Done, None)
            .expect("second closes");
        automation::edge_add(tx, on, second.id, Some(ERROR_EXIT), EdgeTarget::Halt, None)
            .expect("second error");
        crate::ops::test_support::start_at(tx, automation.id, first.id);
        Picture { automation, project, first_action, first, second }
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
        placement: &AutomationPlacement,
    ) -> AutomationRunDef {
        crate::ops::automation_run::current_defs(tx.conn(), run.id)
            .expect("defs")
            .into_iter()
            .find(|d| d.placement_id == Some(placement.id))
            .expect("the spot's step")
    }

    fn opened(tx: &WriteTx<'_>, run: &AutomationRun, placement: &AutomationPlacement) -> Opening {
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

    /// A task to work on, ready to be reserved.
    fn a_task(tx: &WriteTx<'_>, project: i64, title: &str) -> Task {
        let task = crate::ops::task::add(
            tx,
            crate::ops::task::NewTask {
                title: title.to_string(),
                project_id: Some(project),
                due: None,
                start: None,
                priority: None,
                notes: String::new(),
                created_by_kind: Some(ActorKind::Ai),
                at_binding_id: None,
                role_id: None,
                made_in_run_step_id: None,
                made_in: None,
            },
        )
        .expect("task");
        crate::ops::task::finish_creating(tx, task.id, crate::model::ActorKind::Ai).expect("finish creating")
    }

    fn outs(tx: &WriteTx<'_>, run_step_id: i64) -> Vec<AutomationRunValue> {
        read::automation_run_values_of(tx.conn(), run_step_id)
            .expect("values")
            .into_iter()
            .filter(|v| v.direction == AutomationPortDirection::Out)
            .collect()
    }

    /// **What a name was declared to take is readable before anything is put down** (`AMB-T-5279`).
    ///
    /// It is what lets the side a person types on say the right command per kind, rather than letting
    /// them find out from a refusal about kinds.
    #[test]
    fn what_a_declared_name_carries_is_readable_by_that_name() {
        with_tx(|tx| {
            let p = picture(tx, false);
            mk_out(tx, &p.first_action, Some("found"), "raised", AutomationPortKind::TaskMake, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first).run_step;

            let kind = |name: &str| {
                let port = match name {
                    "nothing of the sort" => 999_999,
                    name => out_port(tx, step.id, None, name),
                };
                out_kind(tx.conn(), step.id, port).expect("read")
            };
            assert_eq!(kind("note"), Some(AutomationPortKind::Value));
            assert_eq!(kind("タスク"), Some(AutomationPortKind::TaskTake));
            assert_eq!(kind("raised"), Some(AutomationPortKind::TaskMake));
            assert_eq!(kind("nothing of the sort"), None, "a name nobody declared");
        });
    }

    /// **A task the step raised along the way is handed on like anything else, and is not reserved.**
    ///
    /// It is a product of the step, not the task the run is working: nothing moves its status, and the
    /// run's stretch goes on naming the task it took ([`take`]).
    #[test]
    fn a_task_raised_along_the_way_is_handed_on_without_being_reserved() {
        with_tx(|tx| {
            let p = picture(tx, false);
            mk_out(tx, &p.first_action, Some("found"), "raised", AutomationPortKind::TaskMake, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first).run_step;
            let working = a_task(tx, p.project, "調べる");
            take(tx, step.id, working.id).expect("take");
            let raised = a_task(tx, p.project, "あとで直す");

            out(tx, step.id, out_port(tx, step.id, None, "raised"), Produced::Task(raised.id)).expect("hand it on");

            let handed = outs(tx, step.id);
            let one = handed.iter().find(|v| v.port_id == out_port(tx, step.id, None, "raised")).expect("the raised task");
            assert_eq!(one.task_id, Some(raised.id));
            assert_eq!(
                read::task_status(tx.conn(), raised.id).expect("read"),
                Some(crate::model::TaskStatus::Todo),
                "nothing reserved it — whoever comes to it next picks it up",
            );
            let stretch = read::automation_run_task_last(tx.conn(), run.id)
                .expect("read")
                .expect("the stretch");
            assert_eq!(stretch.task_id, Some(working.id), "the run is still working the task it took");
        });
    }

    #[test]
    fn a_task_of_another_project_is_not_handed_on() {
        with_tx(|tx| {
            let p = picture(tx, false);
            mk_out(tx, &p.first_action, Some("found"), "raised", AutomationPortKind::TaskMake, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first).run_step;
            let elsewhere = mk_project(tx, "よそ");
            let theirs = a_task(tx, elsewhere, "よそのタスク");

            let refused = take(tx, step.id, theirs.id).expect_err("another project's task to work");
            assert!(refused.to_string().contains("another project"), "{refused}");
            let raised = out_port(tx, step.id, None, "raised");
            let refused = out(tx, step.id, raised, Produced::Task(theirs.id))
                .expect_err("another project's task raised");
            assert!(refused.to_string().contains("another project"), "{refused}");
            assert!(outs(tx, step.id).is_empty(), "nothing was put down");
            assert_eq!(
                read::task_status(tx.conn(), theirs.id).expect("read"),
                Some(TaskStatus::Todo),
                "refused before it was reserved",
            );

            let ours = a_task(tx, p.project, "うちのタスク");
            out(tx, step.id, raised, Produced::Task(ours.id)).expect("the run's own project's task");
        });
    }

    #[test]
    fn taking_a_task_reserves_it_and_declares_it_in_one_act() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            let task = a_task(tx, p.project, "SCENARIO SEED — the one to work");

            let taken = take(tx, step.run_step.id, task.id).expect("take");
            assert_eq!(taken.status, TaskStatus::InProgress);

            let stretch = read::automation_run_task(tx.conn(), step.run_step.run_task_id.unwrap())
                .expect("read")
                .expect("the stretch");
            assert_eq!(stretch.task_id, Some(task.id), "the stretch is about this task");

            let declared = outs(tx, step.run_step.id);
            assert_eq!(declared.len(), 1);
            assert_eq!(declared[0].kind, AutomationPortKind::TaskTake);
            assert_eq!(declared[0].task_id, Some(task.id));
            assert_eq!(
                declared[0].exit_id,
                way_out(tx, step.run_step.id, "found"),
                "the one way out that declares it was never in question",
            );
        });
    }

    #[test]
    fn a_task_somebody_else_holds_is_not_taken() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            let task = a_task(tx, p.project, "SCENARIO SEED — already held");
            crate::ops::task::set_status(tx, task.id, TaskStatus::InProgress, crate::model::ActorKind::Ai).expect("reserve");

            let refused = take(tx, step.run_step.id, task.id).expect_err("already reserved");
            assert!(refused.to_string().contains("cannot reserve"), "{refused}");
            assert!(outs(tx, step.run_step.id).is_empty(), "nothing was declared either");
        });
    }

    /// **An output is one way out's** (`AMB-D-961`). Two ways out declaring an output of one name are two
    /// ports, and a value put down on one belongs to its way out from that moment: leaving by the other
    /// way out finds its own output still missing, and the value on the first stays behind with the way
    /// out it was put down on.
    #[test]
    fn a_value_is_put_down_on_one_way_out_s_output() {
        with_tx(|tx| {
            let p = picture(tx, true);
            mk_out(tx, &p.first_action, None, "note", AutomationPortKind::Value, true);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first).run_step;
            let found = way_out(tx, step.id, "found");
            let on_found = out_port(tx, step.id, found, "note");
            let done_exit = exits_of(&crate::ops::automation_run::def_of(tx.conn(), &step).unwrap().unwrap())
                .unwrap()
                .into_iter()
                .find(|e| e.name == DONE_EXIT)
                .expect("the done way out")
                .id;
            let on_done = out_port(tx, step.id, Some(done_exit), "note");
            assert_ne!(on_found, on_done, "one name, two ports");

            let put = out(tx, step.id, on_found, Produced::Value("for found")).expect("out");
            assert_eq!(put.exit_id, found, "it is the way out's the moment it is put down");
            let refused = done(tx, step.id, Some(done_exit), "Nothing to fix.").expect_err("still missing");
            assert!(refused.to_string().contains(&format!("{on_done} (note)")), "{refused}");

            out(tx, step.id, on_done, Produced::Value("for the done one")).expect("out");
            done(tx, step.id, Some(done_exit), "Nothing to fix.").expect("done");
            let kept = outs(tx, step.id);
            assert_eq!(kept.len(), 2, "the value on the other way out is kept as the record");
            assert!(kept.iter().any(|v| v.port_id == on_found && v.exit_id == found));
        });
    }

    #[test]
    fn what_is_put_down_has_to_be_declared_and_of_the_declared_kind() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);

            let unknown = out(tx, step.run_step.id, 999_999, Produced::Value("x"))
                .expect_err("nobody declared it");
            assert!(unknown.to_string().contains("declares no output '999999'"), "{unknown}");
            assert!(unknown.to_string().contains("(note)"), "and names the ones it does: {unknown}");

            let wrong_kind = out(tx, step.run_step.id, out_port(tx, step.run_step.id, None, "note"), Produced::Task(1))
                .expect_err("a note is a value");
            assert!(wrong_kind.to_string().contains("hands on a value"), "{wrong_kind}");

            out(tx, step.run_step.id, out_port(tx, step.run_step.id, None, "note"), Produced::Value("what I found")).expect("out");
        });
    }

    #[test]
    fn putting_the_same_name_down_twice_leaves_the_later_one() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);

            out(tx, step.run_step.id, out_port(tx, step.run_step.id, None, "note"), Produced::Value("first")).expect("out");
            out(tx, step.run_step.id, out_port(tx, step.run_step.id, None, "note"), Produced::Value("second")).expect("out again");
            let standing = outs(tx, step.run_step.id);
            assert_eq!(standing.len(), 1);
            assert_eq!(standing[0].value.as_deref(), Some("second"));
        });
    }

    #[test]
    fn the_way_out_is_stamped_across_what_was_put_down_and_the_run_walks_on() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            let task = a_task(tx, p.project, "SCENARIO SEED — the one to work");
            take(tx, step.run_step.id, task.id).expect("take");
            out(tx, step.run_step.id, out_port(tx, step.run_step.id, None, "note"), Produced::Value("what I found")).expect("out");

            let found = way_out(tx, step.run_step.id, "found");
            let next = done(tx, step.run_step.id, found, "Looked at it.").expect("done");
            match next {
                Next::Step(def) => assert_eq!(def.step_id, Some(p.second.id)),
                other => panic!("the edge goes on to the second step: {other:?}"),
            }
            let note = outs(tx, step.run_step.id)
                .into_iter()
                .find(|v| v.port_id == out_port(tx, step.run_step.id, None, "note"))
                .expect("the note");
            assert_eq!(note.exit_id, found);

            let ended = read::automation_run_step(tx.conn(), step.run_step.id)
                .expect("read")
                .expect("the execution");
            assert_eq!(ended.status, AutomationRunStepStatus::Done);
            assert_eq!(ended.exit_id, found);
            assert_eq!(ended.report, "Looked at it.");
        });
    }

    #[test]
    fn a_required_output_that_is_missing_is_named_and_the_step_does_not_end() {
        with_tx(|tx| {
            let p = picture(tx, true);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            let task = a_task(tx, p.project, "SCENARIO SEED — the one to work");
            take(tx, step.run_step.id, task.id).expect("take");

            let refused = done(tx, step.run_step.id, way_out(tx, step.run_step.id, "found"), "Looked at it.")
                .expect_err("the note is required");
            assert!(refused.to_string().contains("note"), "{refused}");
            let still = read::automation_run_step(tx.conn(), step.run_step.id)
                .expect("read")
                .expect("the execution");
            assert_eq!(still.status, AutomationRunStepStatus::Running, "it has not ended");
        });
    }

    #[test]
    fn a_report_is_owed_by_every_step_that_took_a_task() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            let task = a_task(tx, p.project, "SCENARIO SEED — the one to work");
            take(tx, step.run_step.id, task.id).expect("take");

            let refused =
                done(tx, step.run_step.id, way_out(tx, step.run_step.id, "found"), "   ")
                .expect_err("a report is owed");
            assert!(refused.to_string().contains("owes a report"), "{refused}");
        });
    }

    #[test]
    fn a_step_that_found_no_task_owes_no_report_and_leaves_no_stretch() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            let stretch_id = step.run_step.run_task_id.expect("a stretch was opened");

            let next = done(tx, step.run_step.id, None, "")
                .expect("done with nothing to say");
            assert!(matches!(next, Next::Closed(_)), "the done way out closes the run: {next:?}");
            let ended = read::automation_run_step(tx.conn(), step.run_step.id)
                .expect("read")
                .expect("the execution");
            assert_eq!(ended.run_task_id, None, "it went looking and found none");
            assert!(
                read::automation_run_task(tx.conn(), stretch_id).expect("read").is_none(),
                "a stretch of a run about nothing is not kept",
            );
        });
    }

    /// **A step after the round's task was deleted stays on the stretch.** The stretch's task reads
    /// empty once the task is gone, but the step did not go looking for one, so it is still part of the
    /// round, and the run log written per stretch carries it.
    #[test]
    fn a_step_after_its_task_was_deleted_stays_on_the_stretch() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let first = opened(tx, &run, &p.first);
            let task = a_task(tx, p.project, "消される");
            take(tx, first.run_step.id, task.id).expect("take");
            done(tx, first.run_step.id, way_out(tx, first.run_step.id, "found"), "Looked at it.")
                .expect("first done");
            let stretch_id = first.run_step.run_task_id.expect("a stretch was opened");

            crate::ops::task::delete(tx, task.id, ActorKind::Human).expect("a person deletes the task");

            let second = opened(tx, &run, &p.second);
            assert_eq!(second.run_step.run_task_id, Some(stretch_id), "the second step opens on the stretch");
            done(tx, second.run_step.id, None, "Fixed it.").expect("second done");

            let ended = read::automation_run_step(tx.conn(), second.run_step.id)
                .expect("read")
                .expect("the execution");
            assert_eq!(ended.run_task_id, Some(stretch_id), "it did not go looking for a task");
            assert!(
                read::automation_run_task(tx.conn(), stretch_id).expect("read").is_some(),
                "the stretch is kept",
            );
        });
    }

    /// **The step that took the task stays on its stretch even if the task is deleted before it ends.**
    #[test]
    fn a_step_whose_taken_task_was_deleted_under_it_stays_on_the_stretch() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            let stretch_id = step.run_step.run_task_id.expect("a stretch was opened");
            let task = a_task(tx, p.project, "消される");
            take(tx, step.run_step.id, task.id).expect("take");
            crate::ops::task::delete(tx, task.id, ActorKind::Human).expect("a person deletes the task");

            done(tx, step.run_step.id, way_out(tx, step.run_step.id, "found"), "Looked at it.")
                .expect("done");

            let ended = read::automation_run_step(tx.conn(), step.run_step.id)
                .expect("read")
                .expect("the execution");
            assert_eq!(ended.run_task_id, Some(stretch_id), "it found one, and took it");
        });
    }

    #[test]
    fn a_way_out_nobody_declared_is_refused_naming_the_declared_ones_and_the_step_stays_running() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            let task = a_task(tx, p.project, "SCENARIO SEED — the one to work");
            take(tx, step.run_step.id, task.id).expect("take");

            // An id no way out of this step carries — another step's, or none at all.
            let found = way_out(tx, step.run_step.id, "found").expect("found");
            let error = way_out(tx, step.run_step.id, ERROR_EXIT).expect("the error way out");
            for said in [9_999, -1] {
                let err = done(tx, step.run_step.id, Some(said), "Did the thing.")
                    .expect_err("a way out the step does not declare");
                assert_eq!(err.code(), "invalid_value");
                let message = err.to_string();
                assert!(message.contains(&format!("--exit {said}")), "what was said: {message}");
                assert!(message.contains(&format!("--exit {found} (\"found\")")), "{message}");
                assert!(message.contains("(\"完了\")"), "{message}");
                assert!(message.contains(&format!("--exit {error} (the error way out")), "{message}");
            }
            let still = read::automation_run_step(tx.conn(), step.run_step.id)
                .expect("read")
                .expect("the execution");
            assert_eq!(still.status, AutomationRunStepStatus::Running, "nothing was recorded");
            assert_eq!(still.exit_id, None);
            assert!(still.report.is_empty(), "{}", still.report);

            // Said again from the list, it finishes.
            done(tx, step.run_step.id, Some(error), "Could not.").expect("the error way out");
        });
    }

    #[test]
    fn a_step_built_to_report_to_its_task_leaves_the_line_with_its_provenance() {
        with_tx(|tx| {
            let p = picture(tx, false);
            automation::step_update(tx, p.first.id, None, None, None, None, Some(true), None, None, None, None, None, None, None)
            .expect("report to task");
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            let task = a_task(tx, p.project, "SCENARIO SEED — the one to work");
            take(tx, step.run_step.id, task.id).expect("take");
            done(tx, step.run_step.id, way_out(tx, step.run_step.id, "found"), "Looked at it.")
                .expect("done");

            let ids = read::task_comment_ids(tx.conn(), task.id).expect("comments");
            assert_eq!(ids.len(), 1);
            let line = read::task_comment(tx.conn(), ids[0]).expect("read").expect("the line");
            assert_eq!(line.text, "Looked at it.");
            assert_eq!(
                line.automation_run_step_id,
                Some(step.run_step.id),
                "which step of which run carried it",
            );
            let ended = read::automation_run_step(tx.conn(), step.run_step.id).expect("read").expect("the step");
            assert!(!ended.report_withheld, "it went where it was owed");
        });
    }

    /// **A step whose task was closed under it still finishes, and leaves no line on it** (`AMB-D-963`).
    ///
    /// A person closes the task while the step runs — the step itself cannot, `task done` being refused
    /// inside it; the step's own report then goes to the run's history alone, and `step-done` must not
    /// fail on the task being closed.
    #[test]
    fn a_step_whose_task_was_closed_under_it_finishes_without_a_line_on_it() {
        with_tx(|tx| {
            let p = picture(tx, false);
            automation::step_update(tx, p.first.id, None, None, None, None, Some(true), None, None, None, None, None, None, None)
                .expect("report to task");
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            let task = a_task(tx, p.project, "閉じる");
            take(tx, step.run_step.id, task.id).expect("take");
            crate::ops::task::set_status(tx, task.id, TaskStatus::Done, crate::model::ActorKind::Ai).expect("a person closes it");

            done(tx, step.run_step.id, way_out(tx, step.run_step.id, "found"), "Looked at it.")
                .expect("the step finishes all the same");

            assert!(
                read::task_comment_ids(tx.conn(), task.id).expect("comments").is_empty(),
                "a closed task is read by nobody",
            );
            let ended = read::automation_run_step(tx.conn(), step.run_step.id)
                .expect("read")
                .expect("the step");
            assert_eq!(ended.report, "Looked at it.", "the report stays on the run's history");
            assert!(ended.report_withheld, "and the history says it was kept off the task");
        });
    }

    /// **Only a report owed to the task can be kept off it.** A step not built to carry its report
    /// there withheld nothing, whatever became of the task.
    #[test]
    fn a_step_not_built_to_report_to_its_task_withholds_nothing() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            let task = a_task(tx, p.project, "閉じる");
            take(tx, step.run_step.id, task.id).expect("take");
            crate::ops::task::set_status(tx, task.id, TaskStatus::Done, crate::model::ActorKind::Ai).expect("a person closes it");

            done(tx, step.run_step.id, way_out(tx, step.run_step.id, "found"), "Looked at it.").expect("done");

            let ended = read::automation_run_step(tx.conn(), step.run_step.id).expect("read").expect("the step");
            assert!(!ended.report_withheld);
        });
    }

    #[test]
    fn a_step_that_has_already_reported_has_nothing_more_to_say() {
        with_tx(|tx| {
            let p = picture(tx, false);
            let run = a_run(tx, &p.automation);
            let step = opened(tx, &run, &p.first);
            done(tx, step.run_step.id, None, "")
                .expect("done");

            let refused = out(tx, step.run_step.id, out_port(tx, step.run_step.id, None, "note"), Produced::Value("late"))
                .expect_err("it has ended");
            assert!(refused.to_string().contains("only a running one"), "{refused}");
        });
    }
}
