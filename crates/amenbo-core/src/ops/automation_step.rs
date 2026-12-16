//! Opening one step of a run: the text its terminal is launched with, and the values it is handed.
//!
//! **A step's agent never goes looking.** By the time the terminal is open, everything the step is to
//! work from is already written into the prompt — the preamble, the task the run is on, what the run
//! has done so far, the values wired into it, and the settings answered where it was placed. An agent that had to fetch would need a
//! vocabulary for fetching, and every step would spend its first turns on it.
//!
//! **What is read from the saved version, and what is not.** The step's own declarations — its ways
//! out, its inputs, its settings — and the wires joined to its inputs come from
//! [`crate::model::AutomationRunDef`], read off the saved version the run points at, so editing an
//! automation cannot change what a run under way is doing (`AMB-D-961`, `AMB-D-1219`). The preamble is not: no row holds it, so it is
//! composed from the build ([`crate::agents::preamble`]) at every launch.
//!
//! **A value travels along a wire and along nothing else.** A later step is handed what an earlier one
//! put on a way out *that a wire joins to this input* — a name matching by accident is not a
//! connection, and the specification says so rather than letting a rename quietly re-plumb a run.
//! Work reaches a run as a task filed with a role before the run starts, and is the task's rather than
//! a step's (`AMB-D-1123`). The one thing that arrives by no wire is what a trigger handed on to a role
//! started by a trigger: the round takes the pending start that keeps it, the step the round starts at
//! is told it, and from there it travels on the wires like anything else (`AMB-D-1133`, `AMB-D-1264`).
//!
//! **Where it ends is `Opened`.** A required input with nothing to fill it is not an error to be
//! reported and forgotten: the run is stopped, in the same transaction, so what the store holds
//! afterwards says a person is owed a look. Handing the task back is the one place every way a run can
//! end is handled ([`super::automation_stop`]).

use crate::error::{Error, Result};
use std::collections::BTreeSet;
use crate::idref::{self, RefKind};
use crate::model::{
    AttachmentTarget, AutomationCfgKind, AutomationPauseKind, AutomationPortDirection, AutomationPortKind, AutomationRun,
    AutomationRunDef, AutomationRunStatus, AutomationRunStep, AutomationRunStepStatus, AutomationRunTask, AutomationRunValue,
    AutomationRewrite, AutomationStoppedReason, RunDefCfg, RunDefExit, RunDefFile, RunDefIn, RunDefKey, RunDefPort,
    StepScript, ERROR_EXIT,
};
use crate::ops::automation_script::Given;
use crate::ops::automation_stop::Ended;
use crate::ops::emit_create;
use crate::store_engine::{read, record, WriteTx};
use crate::time::Timestamp;

/// What a step's terminal is opened with.
#[derive(Clone, Debug)]
pub struct Opening {
    /// The execution row this step is being run under — what a report, a value or an attachment hangs
    /// off from here on.
    pub run_step: AutomationRunStep,
    /// The step as the run reads it — the agent to start, the model, whether it may wait for a person,
    /// and where its working folder is taken from.
    pub run_def: AutomationRunDef,
    /// The whole text handed to the agent, preamble first and the step's own prompt after the material
    /// it is to read — or, on a step run in a clean room, the step's own prompt and the fixed sentences
    /// after it, and nothing else ([`clean_room_prompt`], `AMB-D-1229`).
    pub text: String,
    /// **The folder the terminal is opened in**: the one the step names, or else the working folder of
    /// the task the run is on. `None` where it has neither, and the pane opens wherever a pane of that
    /// project opens.
    ///
    /// It is resolved here rather than carried from where the automation was built, because what
    /// `work_dir_ref` holds is a name and not a path ([`working_folder`]): the answer is given once,
    /// on the setting or the input it names, and every step that reads it reads the same one.
    pub folder: Option<String>,
    /// **What a clean-room step is handed in its room** (`AMB-D-1226`): each input that stands ready
    /// and each file the step is handed to read, with the path inside the room it is put down at — the
    /// same in a test run, which makes no room. `None` on a step not run in a clean room.
    ///
    /// Nothing is put down here: the room is made outside this transaction at the path chosen for it
    /// and kept on the execution ([`AutomationRunStep::room`], [`crate::tmpdir::make_room`]), the files
    /// are put down in it ([`super::automation_room::Room::place`]), and what came of that is written
    /// down ([`super::automation_report::room_placed`]). The room is removed once the step is closed,
    /// whichever way it ends.
    pub room: Option<super::automation_room::Room>,
    /// **The names [`Opening::text`] gives the files of a clean-room step's room** — what it reads, the
    /// file it names its way out in, and the file each output is written to — so what it wrote is read
    /// back by the same names. `None` on a step not run in a clean room.
    pub room_names: Option<RoomNames>,
}

/// The ways opening a step can end.
#[derive(Clone, Debug)]
pub enum Opened {
    /// Open a terminal on this.
    Ready(Box<Opening>),
    /// **The step was a built-in, and it has been carried out** (`AMB-D-964`). No terminal is opened:
    /// the step has already reported, and `next` is what its way out leads to — read and acted on
    /// exactly as a report from an agent's step would be ([`super::automation_report::Next`]).
    Carried { run_step_id: i64, next: super::automation_report::Next },
    /// A required input had nothing wired into it that has actually been produced, so no terminal was
    /// opened and the run was stopped. `missing` names the inputs, for the sentence a person reads,
    Stopped { run: AutomationRun, missing: Vec<String> },
    /// **The agent this step asks for is not one this machine can start**, so no terminal was opened
    /// and the run was stopped with [`AutomationStoppedReason::NoAgent`]. `agent` is the one that was
    /// asked for, which is not on the run row and is what the sentence needs.
    NoAgent { run: AutomationRun, agent: String },
    /// **This step takes a fresh task while the one before is still in progress**, so no terminal was
    /// opened and the run was failed with [`AutomationStoppedReason::LeftTaskOpen`] (`AMB-D-967`).
    LeftTaskOpen { run: AutomationRun },
    /// **The run was paused before this step, which was not opened.** A run asked to pause before its
    /// next task that has come to the step that takes one (`AMB-D-1009`), whether or not a task stands
    /// ready; or one asked to pause that came to the step that takes a task with none to take yet — a
    /// step never opened never reports, so this is where the pause takes hold.
    Waiting { run: AutomationRun },
    /// **The step takes a task, and there is none to take** (`AMB-D-969`, `AMB-D-1130`) — or the round
    /// of a role started by a trigger starts here, and no pending start of the role is there to take
    /// (`AMB-D-1259`). The run ended here, completed with the step never opened, and its seat is left for
    /// the launch to fill once a task or a pending start turns up
    /// ([`super::automation_run::end_with_no_task`]).
    LeftToWait { run: AutomationRun },
    /// **The step takes a task, and the run's seat is one still to go** — the headcount of its role was
    /// lowered on the launch below the runs under way in it
    /// ([`super::automation_run::over_headcount`]), the most runs that go at once was lowered on the
    /// launch below the runs of the automation under way ([`super::automation_run::over_run_limit`]),
    /// its role is stopped taking tasks for the launch ([`super::automation_run::role_held`]), or the
    /// automation is at that most while another role has work waiting
    /// ([`super::automation_run::yields_at_run_limit`]). The run
    /// ended here, completed with the step never opened and no task taken, so the seat goes as its run
    /// finishes a task and none under way is stopped.
    LetGo { run: AutomationRun },
    /// **The step is the first of an action that takes one run at a time, and the action is not free**
    /// — another run is inside it, or came to it first and goes in before this one
    /// ([`super::automation_run::room_for`]). Nothing was written, so the run still stands before this
    /// step and the next look opens it again; the action is free once the run inside leaves it by a
    /// line out of the action, pauses before its next task, or ends. `behind` is the run it waits
    /// behind. Where a pause had been asked for, `run` has been paused here instead, as
    /// [`Opened::Waiting`]'s is: nothing is under way, so there is no action to wait out.
    WaitsForRoom { run: AutomationRun, behind: i64 },
    /// **The step is a built-in that holds it open** (`AMB-D-983`): its execution stands under way, as
    /// an agent's does while it works, and nothing was carried out. No terminal is opened for it — the
    /// thread that keeps runs going ends it once its time has come
    /// ([`super::automation_builtin::time_up`]).
    Holding { run_step_id: i64 },
    /// **The step is a script** (`AMB-D-1016`): its execution is written down and its inputs are
    /// gathered, and no agent is started. Its program is started on this outside any transaction —
    /// by the app on a terminal nobody writes into, through [`super::automation_script::prepare`] —
    /// and what came of it is written down by [`super::automation_report::script_ran`].
    Script(Box<ScriptOpening>),
}

/// What a script step's program is started on.
#[derive(Clone, Debug)]
pub struct ScriptOpening {
    /// The execution row this step is being run under, as [`Opening::run_step`] is.
    pub run_step: AutomationRunStep,
    /// The program, its arguments and its timeout, as the step stood at launch.
    pub script: StepScript,
    /// Each input that stands ready, under the name its port was declared with.
    pub ins: Vec<(String, ScriptIn)>,
    /// **What the trigger handed on**, at the step a round of a role started by a trigger starts at
    /// (`AMB-D-1133`, `AMB-D-1264`) — `None` at every other step, and where the pending start the round
    /// took was handed nothing. Its files are read by the method of the same name.
    pub start: Option<StartHanded>,
}

/// **What a trigger handed on to a role started by a trigger** (`AMB-D-1264`), as the pending start the
/// round took keeps it ([`crate::model::AutomationPendingStart`]): its title, notes and data (JSON) on
/// the pending start, and its files attached to it.
#[derive(Clone, Debug)]
pub struct StartHanded {
    pub title: Option<String>,
    pub notes: Option<String>,
    pub data: Option<String>,
    pub files: Vec<crate::model::Attachment>,
}

/// **What the step a round starts at is handed** of what the trigger that wrote `pending`, the pending
/// start the round took, handed on — `None` where it was handed nothing.
fn start_handed(
    conn: &rusqlite::Connection,
    pending: &crate::model::AutomationPendingStart,
) -> Result<Option<StartHanded>> {
    let mut files = Vec::new();
    for id in read::live_attachment_ids_for_target(conn, AttachmentTarget::AutomationPendingStart, pending.id)? {
        if let Some(file) = read::attachment(conn, id)? {
            files.push(file);
        }
    }
    let said = |text: &Option<String>| text.clone().filter(|t| !t.trim().is_empty());
    let handed = StartHanded {
        title: said(&pending.title),
        notes: said(&pending.notes),
        data: said(&pending.data),
        files,
    };
    let nothing = handed.title.is_none() && handed.notes.is_none() && handed.data.is_none() && handed.files.is_empty();
    Ok((!nothing).then_some(handed))
}

/// One input of a script step, as the run holds it. A file is named by its bytes in the blob store,
/// which this transaction cannot reach: [`ScriptOpening::given`] reads them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScriptIn {
    /// A value as it is, or the `AMB-T-<n>` of a task.
    Text(String),
    /// A file attached to the run, by its name and its content address.
    File { filename: String, blob_hash: String },
}

impl ScriptOpening {
    /// **The inputs as the program is handed them**, a file's bytes read out of `blobs`.
    pub fn given(&self, blobs: &crate::blob::BlobStore) -> Result<Vec<(String, Given)>> {
        self.ins
            .iter()
            .map(|(name, input)| {
                let given = match input {
                    ScriptIn::Text(text) => Given::Text(text.clone()),
                    ScriptIn::File { filename, blob_hash } => {
                        Given::File { name: filename.clone(), bytes: blobs.read(blob_hash)? }
                    }
                };
                Ok::<_, Error>((name.clone(), given))
            })
            .collect()
    }

    /// **What the trigger handed on, as the program is handed it** (`input.json`'s `start`), each file's
    /// bytes read out of `blobs`. A link attached in place of a file has no bytes, and is left out.
    pub fn start(&self, blobs: &crate::blob::BlobStore) -> Result<Option<super::automation_script::Start>> {
        let Some(handed) = &self.start else { return Ok(None) };
        let mut files = Vec::new();
        for file in &handed.files {
            let Some(hash) = &file.blob_hash else { continue };
            let name = file.filename.clone().unwrap_or_else(|| "file".to_string());
            files.push((name, blobs.read(hash)?));
        }
        Ok(Some(super::automation_script::Start {
            title: handed.title.clone(),
            notes: handed.notes.clone(),
            data: handed.data.clone(),
            files,
        }))
    }
}

/// `<what> '<id>' not found`, the uncoded refusal the automation entities take
/// ([`crate::ops::automation`] says why).
fn not_found(what: &str, id: i64) -> Error {
    Error::not_found(format!("{what} '{id}' not found"))
}

/// **Open one step of a run**: work out what it is handed, write the execution down, and build the text
/// its terminal is launched with.
///
/// The order is deliberate. Everything is resolved before anything is written, so a run that is about
/// to be stopped for a missing input does not first leave a half-opened execution behind it.
///
/// **A step that takes a fresh task opens a new stretch of the run**; every other step joins the one
/// under way. That is what bounds the story a step is told: a run that goes round three tasks tells
/// each step about its own task and not about the two before it.
///
/// **`startable` is what this machine can start**, handed in for the reason
/// [`crate::ops::automation_run::Launcher`] hands it in: the store cannot see a person's `PATH`.
/// `None` is nobody asked, and then no step is judged on its agent (`AMB-D-792`).
///
/// **`outside` is a built-in's work that drives git, already done** before this transaction
/// ([`super::automation_builtin::work_outside`]), so the fetch does not hold every other writer to
/// the store while it waits on the remote. Here it is only written down.
///
/// **`at` names the step** ([`RunDefKey`]): which step of which placement, in which saved version — the
/// one the run points at, as [`super::automation_run::next_def`] answers it.
pub fn open(
    tx: &WriteTx<'_>,
    run_id: i64,
    at: RunDefKey,
    startable: Option<&[String]>,
    outside: Option<super::automation_builtin::DoneOutside>,
) -> Result<Opened> {
    open_as(tx, run_id, at, startable, outside, false)
}

/// [`open`] for a test run ([`super::automation_rehearse`]): **a built-in is opened as an agent's step
/// is**, handed its inputs and written down, and neither carried out, held nor waited on — what it
/// would have done is the test run's to stand in for. Its [`Opening::text`] is empty: no terminal is
/// started on it.
///
/// **A clean-room step makes no room**: no path is chosen for one, and its [`Opening::text`] names its
/// files by the paths inside the room the step decided, as a launch does.
pub(crate) fn open_rehearsing(
    tx: &WriteTx<'_>,
    run_id: i64,
    at: RunDefKey,
    startable: Option<&[String]>,
) -> Result<Opened> {
    open_as(tx, run_id, at, startable, None, true)
}

fn open_as(
    tx: &WriteTx<'_>,
    run_id: i64,
    at: RunDefKey,
    startable: Option<&[String]>,
    outside: Option<super::automation_builtin::DoneOutside>,
    rehearsing: bool,
) -> Result<Opened> {
    let conn = tx.conn();
    let run = read::automation_run(conn, run_id)?.ok_or_else(|| not_found("run", run_id))?;
    if run.status != AutomationRunStatus::Running {
        return Err(Error::invalid(format!(
            "run '{run_id}' is {}, and only a running one opens a step",
            run.status.as_str()
        )));
    }
    let def = super::automation_run::def_at(conn, run_id, at)?.ok_or_else(|| {
        Error::not_found(format!(
            "step '{}' of placement '{}' in version {} of run '{run_id}''s automation not found",
            at.step_id.unwrap_or_default(),
            at.placement_id.unwrap_or_default(),
            at.automation_version.unwrap_or_default(),
        ))
    })?;
    // **The agent is asked for again here.** The launch check asked it of every step the run can
    // reach (`crate::ops::automation_run::check`), but that was once, and a run is out for as long
    // as its work takes — an agent uninstalled in the middle of one leaves every step after it with
    // nothing to open. A run left `running` on that would hold its task for the rest of the session,
    // so it is ended here with the reason that says which of the five this is.
    // A built-in names no agent: Amenbo carries it out itself. Nor does a script: its program is
    // what is started.
    if let (Some(startable), None, None) = (startable, def.builtin.as_ref(), def.script.as_ref()) {
        if !startable.iter().any(|id| id == &def.agent) {
            let stopped = gave_up(tx, run)?;
            return Ok(Opened::NoAgent { run: stopped.run, agent: def.agent });
        }
    }
    let exits: Vec<RunDefExit> = serde_json::from_str(&def.exits).map_err(Error::from)?;
    let ins: Vec<RunDefIn> = serde_json::from_str(&def.ins).map_err(Error::from)?;

    // The stretch this execution belongs to, decided before anything is written: a step that takes a
    // fresh task starts one, and every other step joins whatever is under way.
    let opens_a_stretch = takes_a_fresh_task(&def, &exits)?;
    let current = read::automation_run_task_last(conn, run_id)?;
    // **The task before is closed before the next is taken** (`AMB-D-967`). The launch check refuses
    // a picture with a line that skips closing it, so this is a safety net for a line the check
    // missed: the run fails rather than leave that task reserved by nobody.
    if opens_a_stretch && super::automation_stop::left_open(tx, current.as_ref())? {
        let stopped = super::automation_stop::ended(
            tx,
            run,
            super::automation_stop::Ending::Failed(AutomationStoppedReason::LeftTaskOpen),
        )?;
        return Ok(Opened::LeftTaskOpen { run: stopped.run });
    }
    // **Where the run starts its next round** is where the round of its seat's role starts
    // (`AMB-D-1123`): the built-in that takes its next task, or, for a role started by a trigger, the
    // step it starts at, which takes none. One standing anywhere else on the picture is a step like any
    // other.
    let round_starts = super::automation_run::round_starts_at(conn, run_id, &def)?;
    // **A run asked to pause before its next task pauses here, without taking one** (`AMB-D-1009`), as
    // does a run of an automation a person stopped. Nothing is written but the pause, so picking it up
    // again opens this step afresh.
    if round_starts && (run.pause_before_next_task || super::automation_stop::automation_stopped(conn, &run)?) {
        let run = super::automation_stop::settle(tx, run, AutomationPauseKind::BeforeNextTask)?.run;
        return Ok(Opened::Waiting { run });
    }
    // **A seat still to go is let go here, before the run takes its next task**, so the seats go in the
    // order their runs finish a task and no task under way is stopped. Nothing is recorded of it: a
    // headcount raised again before then leaves the run in its seat. **So is a run past the most that go
    // at once**, lowered on the launch (`AMB-D-1145`), the same way. **So is a seat of a role stopped
    // taking tasks**: it stays empty until the role is taken up again, and is filled then. **So is a
    // run at the most that go at once while another role has work waiting** (`AMB-D-1145`), once it has
    // finished a task: the seat goes to whatever has waited longest rather than round to the same role.
    // Where the launch ranks its roles (`AMB-D-1267`), only work waiting for a role above it counts, and
    // the seat goes to the highest of them; with none above, the run keeps its seat and takes its next.
    if !rehearsing
        && round_starts
        && (super::automation_run::over_headcount(conn, &run)?
            || super::automation_run::over_run_limit(conn, &run)?
            || super::automation_run::role_held(conn, &run)?
            || super::automation_run::yields_at_run_limit(conn, &run)?)
    {
        let ended = super::automation_stop::ended(tx, run, super::automation_stop::Ending::Completed)?;
        return Ok(Opened::LetGo { run: ended.run });
    }

    // Every input, and what is actually standing ready to fill it.
    let mut handed: Vec<Handed> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    for input in &ins {
        match latest_for(tx, run_id, input, current.as_ref())? {
            Some(found) => handed.push(found),
            None if input.port.required => missing.push(input.port.name.clone()),
            None => {}
        }
    }
    if !missing.is_empty() {
        let stopped = stop(tx, run)?;
        return Ok(Opened::Stopped { run: stopped.run, missing });
    }
    // **A round of a role started by a trigger starts by taking a pending start of the role**
    // (`AMB-D-1259`) — the one waiting longest, found before anything is written. With none, the run ends
    // here as one that comes to the built-in that takes a task with none to take does, its seat left for
    // the launch to fill once a trigger writes one — unless a pause was asked for, which takes hold here
    // instead. A test run takes none: it walks a version nobody else is in.
    let next_start = match (rehearsing, round_starts) {
        (false, true) => match super::automation_run::trigger_role_of(conn, &run)? {
            Some(role_id) => match super::automation_run::takeable_starts(conn, role_id)?.into_iter().next() {
                Some(next) => Some(next),
                None => {
                    return Ok(match run.pause_requested {
                        true => Opened::Waiting {
                            run: super::automation_stop::settle(tx, run, AutomationPauseKind::EndOfAction)?.run,
                        },
                        false => Opened::LeftToWait { run: super::automation_run::end_with_no_task(tx, run)? },
                    });
                }
            },
            None => None,
        },
        _ => None,
    };
    // Asked before anything is written, so the built-in that takes a task, with none to take, leaves
    // no execution behind it (`super::automation_builtin::waiting`). The run ends here, its seat left
    // for the launch to fill once a task turns up — unless a pause was asked for, which takes hold here
    // instead, since a step that is never opened never reports.
    if !rehearsing && super::automation_builtin::waiting(conn, &run, &def)? {
        return Ok(match run.pause_requested {
            true => Opened::Waiting {
                run: super::automation_stop::settle(tx, run, AutomationPauseKind::EndOfAction)?.run,
            },
            false => Opened::LeftToWait { run: super::automation_run::end_with_no_task(tx, run)? },
        });
    }
    // **An action that takes one run at a time is gone into in arrival order, one run at a time.**
    // Asked here, after a built-in's own wait, so a run that ends there for want of a task never holds
    // a place in the line; and before anything is written, so a run kept out leaves nothing
    // behind it on each look. A test run is not kept out: it walks a version nobody else is in.
    if !rehearsing {
        if let Some(room) = super::automation_run::room_for(conn, &run, &def)? {
            let run = match run.pause_requested {
                true => super::automation_stop::settle(tx, run, AutomationPauseKind::EndOfAction)?.run,
                false => run,
            };
            return Ok(Opened::WaitsForRoom { run, behind: room.behind });
        }
    }

    // **The round takes its pending start here**, once nothing keeps it out of the step: the one the
    // round before held is let go, that round being over, and this one is held until the round is
    // (`AMB-D-1264`). **The step the round starts at is handed what the trigger handed on**
    // (`AMB-D-1133`), and no step after it: it is that step's to hand on along a wire.
    let start = match &next_start {
        Some(next) => start_handed(conn, &super::automation_run::take_start(tx, &run, next)?)?,
        None => None,
    };

    let now = Timestamp::now();
    let stretch = match (opens_a_stretch, &current) {
        (true, _) => Some(new_stretch(tx, run_id, current.as_ref(), now)?),
        (false, Some(open_now)) => Some(open_now.clone()),
        (false, None) => None,
    };
    let run_step = new_execution(tx, &run, &def, stretch.as_ref(), now, rehearsing)?;
    for found in &handed {
        write_in(tx, &run_step, found, now)?;
    }
    if rehearsing && (def.builtin.is_some() || def.script.is_some()) {
        return Ok(Opened::Ready(Box::new(Opening {
            run_step,
            run_def: def,
            text: String::new(),
            folder: None,
            room: None,
            room_names: None,
        })));
    }
    if let Some(script) = def.script.clone() {
        let ins = script_ins(tx, &handed)?;
        return Ok(Opened::Script(Box::new(ScriptOpening { run_step, script, ins, start })));
    }
    // A built-in that holds its step open is not carried out: it stands under way until the watch
    // ends it (`AMB-D-983`).
    if let Some(held) = super::automation_builtin::hold(tx, &run_step, &def, &exits)? {
        return Ok(match held {
            super::automation_builtin::Held::Holding => Opened::Holding { run_step_id: run_step.id },
            super::automation_builtin::Held::FellOver(next) => Opened::Carried { run_step_id: run_step.id, next: *next },
        });
    }
    if def.builtin.is_some() {
        let ins: Vec<(String, Option<String>)> = handed
            .iter()
            .map(|h| (h.port.name.clone(), h.from.value.clone()))
            .collect();
        let task_id = stretch.as_ref().and_then(|s| s.task_id);
        let next =
            super::automation_builtin::carry_out(tx, &run, &run_step, &def, &exits, &ins, task_id, outside)?;
        return Ok(Opened::Carried { run_step_id: run_step.id, next });
    }
    // **A step run in a clean room is told only its own prompt and the sentences that say where its
    // files lie** (`AMB-D-1229`): no preamble, and nothing of the run or the task.
    let (text, room, room_names) = match def.clean_room {
        true => {
            let room = room_for(tx, &def, &handed)?;
            let names = room_names_for(&def, &ins, &room, &exits)?;
            (clean_room_prompt(tx, &def, &exits, &names)?, Some(room), Some(names))
        }
        false => (compose(tx, &def, &exits, &handed, start.as_ref(), stretch.as_ref())?, None, None),
    };
    let folder = match working_folder(&def, &handed)? {
        Some(named) => Some(named),
        None => task_folder(conn, run.project_id, stretch.as_ref())?,
    };
    Ok(Opened::Ready(Box::new(Opening { run_step, run_def: def, text, folder, room, room_names })))
}

/// **What a clean-room step is handed in its room**: each input that stands ready, then each file the
/// step is handed to read, read off the saved version the run points at (`AMB-D-1219`). A value and a
/// link attached in place of a file go in as text, and a file as its bytes. A file that is gone is left
/// out, as an input with nothing in it is, and so is a task: what a task holds is not the room's to
/// hand.
fn room_for(
    tx: &WriteTx<'_>,
    def: &AutomationRunDef,
    handed: &[Handed],
) -> Result<super::automation_room::Room> {
    use super::automation_room::{Room, RoomIn, RoomInput};
    let mut ins = Vec::new();
    for one in handed {
        let held = match one.port.kind {
            AutomationPortKind::Value => RoomIn::Text(one.from.value.clone().unwrap_or_default()),
            AutomationPortKind::File => {
                let held = match one.from.attachment_id {
                    Some(id) => read::attachment(tx.conn(), id)?,
                    None => None,
                };
                match held {
                    Some(held) => match (held.blob_hash, held.url) {
                        (Some(blob_hash), _) => RoomIn::Blob { blob_hash },
                        (None, Some(url)) => RoomIn::Text(url),
                        (None, None) => continue,
                    },
                    None => continue,
                }
            }
            AutomationPortKind::TaskTake | AutomationPortKind::TaskMake => continue,
        };
        ins.push(RoomInput {
            port_id: one.port.id,
            name: one.port.name.clone(),
            room_path: one.port.room_path.clone(),
            held,
        });
    }
    Room::new(ins, &def.read_files(), &def.name)
}

/// **Where this step's terminal is opened.** `work_dir_ref` names a setting or an input rather than
/// holding a path, so the answer is given once — while the automation was built, or by whatever step
/// produced the value — and read here at the moment the terminal is started.
///
/// The settings are asked first, and the inputs after. A setting is the answer somebody wrote for this
/// step, while an input is whatever the step before it handed over; where a name is both, what was
/// written for the step is the more deliberate of the two.
///
/// A name that matches neither is `None` rather than a refusal: the pane opens in the task's working
/// folder ([`task_folder`]), or else where a pane of that project opens, and a step that could not be
/// run at all is the launch check's to have refused ([`crate::ops::automation_run::check`]).
fn working_folder(def: &AutomationRunDef, handed: &[Handed]) -> Result<Option<String>> {
    let Some(name) = def.work_dir_ref.as_deref() else {
        return Ok(None);
    };
    let cfg: Vec<RunDefCfg> = serde_json::from_str(&def.cfg).map_err(Error::from)?;
    if let Some(answer) = cfg.iter().find(|one| one.name == name) {
        return Ok(answer.value.as_deref().map(unquoted));
    }
    Ok(handed.iter().find(|one| one.port.name == name).and_then(|one| one.from.value.clone()))
}

/// **Where a step that names no folder is opened**: the working folder (`at`) of the task the run is
/// on, found among the folders bound to the run's project as the built-in that cuts a worktree finds
/// it ([`super::automation_builtin_cut::repository`]), so every step of one run works in the same
/// place.
///
/// `None` before the run has taken a task, for a task with no `at`, and for a folder that is not on
/// disk: the pane then opens wherever a pane of that project opens.
fn task_folder(
    conn: &rusqlite::Connection,
    project_id: i64,
    stretch: Option<&AutomationRunTask>,
) -> Result<Option<String>> {
    let Some(task_id) = stretch.and_then(|s| s.task_id) else {
        return Ok(None);
    };
    let Some(at) = read::task(conn, task_id)?.and_then(|task| task.at_binding_id) else {
        return Ok(None);
    };
    Ok(crate::overview::bound_folders(conn)?
        .into_iter()
        .find(|f| f.id == at && f.project_id == project_id)
        .filter(|f| std::path::Path::new(&f.dir).is_dir())
        .map(|f| f.dir))
}

/// **What a script step is handed**, input by input. A value is its text and a task its `AMB-T-<n>`, as
/// the prompt of an agent's step spells them. A file is named by the bytes it holds, and a link
/// attached in place of one is handed as its URL. A file that is gone is left out, as an input with
/// nothing in it is.
fn script_ins(tx: &WriteTx<'_>, handed: &[Handed]) -> Result<Vec<(String, ScriptIn)>> {
    let mut ins = Vec::new();
    for one in handed {
        let input = match one.port.kind {
            AutomationPortKind::Value => ScriptIn::Text(one.from.value.clone().unwrap_or_default()),
            AutomationPortKind::File => {
                let held = match one.from.attachment_id {
                    Some(id) => read::attachment(tx.conn(), id)?,
                    None => None,
                };
                match held {
                    Some(held) => match (held.blob_hash, held.url) {
                        (Some(blob_hash), _) => ScriptIn::File {
                            filename: held.filename.unwrap_or_else(|| "file".to_string()),
                            blob_hash,
                        },
                        (None, Some(url)) => ScriptIn::Text(url),
                        (None, None) => continue,
                    },
                    None => continue,
                }
            }
            AutomationPortKind::TaskTake | AutomationPortKind::TaskMake => match one.from.task_id {
                Some(id) => ScriptIn::Text(idref::task(id)),
                None => continue,
            },
        };
        ins.push((one.port.name.clone(), input));
    }
    Ok(ins)
}

/// One setting's answer as the text it says. A setting's value is JSON (`automation_cfg.value`), so a
/// folder is written `"/work/here"` — quotes and all — and a value that is not a JSON string (a number,
/// or one written by hand) is taken as it stands rather than refused.
fn unquoted(value: &str) -> String {
    serde_json::from_str::<String>(value).unwrap_or_else(|_| value.to_string())
}

/// **A task filter's answer as the expression `task list --filter` takes.**
///
/// The answer is kept as one list per part — `{"status":["todo"],"ready":["yes"]}` — because that is the
/// shape the build screen presses chips into. The expression is the reading filterGrammar gives it: the
/// values of one part comma-joined (any-of), and the parts space-joined (both) — except `dim`, whose
/// values are each a `dim:<axis>=<value>` token of their own. A part written as one string rather than
/// a list is read as a list of one.
///
/// The order the tasks are taken in is kept beside the parts, under [`TASKFILTER_SORT_KEY`], and is not
/// one of them: it says which comes first, not which are in ([`taskfilter_sort`]).
///
/// `None` is an answer that is not an object of parts, or one with no part in it. Nothing is checked
/// against the grammar here: `automation cfg-set` parses the expression before it writes the answer.
pub fn taskfilter_expr(value: &str) -> Option<String> {
    let serde_json::Value::Object(parts) = serde_json::from_str(value).ok()? else {
        return None;
    };
    let mut out = Vec::new();
    for (key, part) in parts {
        if key == TASKFILTER_SORT_KEY {
            continue;
        }
        let values: Vec<String> = match part {
            serde_json::Value::String(one) => vec![one],
            serde_json::Value::Array(many) => many
                .into_iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect(),
            _ => Vec::new(),
        };
        if values.is_empty() {
            continue;
        }
        // A `dim:` value is the user's own text and may hold a comma, so the grammar gives it no
        // comma-joined any-of: each value is a token of its own, and tokens naming one axis fold into
        // any-of while tokens naming different axes AND (`AMB-D-655`).
        if key == "dim" {
            out.extend(values.iter().map(|one| format!("dim:{one}")));
        } else {
            out.push(format!("{key}:{}", values.join(",")));
        }
    }
    (!out.is_empty()).then(|| out.join(" "))
}

/// The key a task filter's answer keeps its order under — the value `task list --sort` takes.
pub const TASKFILTER_SORT_KEY: &str = "sort";

/// The order a task filter is taken in when its answer names none: the highest priority first, which is
/// what "the top one" means to a person reading a queue.
pub const TASKFILTER_SORT_DEFAULT: &str = "priority";

/// **The order a task filter's answer takes its tasks in**, as `task list --sort` spells it. An answer
/// that names none — or is not an object at all — is taken highest priority first
/// ([`TASKFILTER_SORT_DEFAULT`]), so a step always runs a list whose top is the same one every time.
pub fn taskfilter_sort(value: &str) -> String {
    serde_json::from_str::<serde_json::Value>(value)
        .ok()
        .and_then(|v| v.get(TASKFILTER_SORT_KEY)?.as_str().map(str::to_string))
        .filter(|sort| !sort.is_empty())
        .unwrap_or_else(|| TASKFILTER_SORT_DEFAULT.to_string())
}

/// One value standing ready for one input: the port it fills, and the row it is copied from.
struct Handed {
    port: RunDefPort,
    from: AutomationRunValue,
}

/// **What is standing ready for one input.** Only what a wire joined to it at launch counts
/// ([`RunDefIn::from`]), and only what was produced within the stretch under way — a value from a task
/// before that one is about a task this step is not working on. Before the run has taken any task, what
/// counts is what the steps before the first stretch produced.
///
/// Where several wires feed one input — two ways out that cannot both be taken, or a step visited
/// twice — the newest wins, `seq` being the move number the producing execution was.
///
/// **A step that opens a stretch of its own reads the one under way too**, the stretch it is about to
/// close. What it is handed there is what a person wired into it — the title of the task a built-in
/// files and takes, what a step before it fetched — and the launch check counts that wire as feeding
/// it, so handing it nothing would stop at run time a run the check let through.
fn latest_for(
    tx: &WriteTx<'_>,
    run_id: i64,
    input: &RunDefIn,
    stretch: Option<&AutomationRunTask>,
) -> Result<Option<Handed>> {
    let conn = tx.conn();
    if input.from.is_empty() {
        return Ok(None);
    }
    let executions = match stretch {
        Some(stretch) => read::automation_run_steps_of_task(conn, stretch.id)?,
        None => read::automation_run_steps_of(conn, run_id)?
            .into_iter()
            .filter(|execution| execution.run_task_id.is_none())
            .collect(),
    };
    let mut best: Option<(i64, AutomationRunValue)> = None;
    for execution in executions {
        for value in read::automation_run_values_of(conn, execution.id)? {
            if value.direction != AutomationPortDirection::Out {
                continue;
            }
            let joined = input.from.iter().any(|source| {
                Some(source.placement_id) == execution.placement_id
                    && Some(source.step_id) == execution.step_id
                    && source.exit_id == value.exit_id
                    && source.port_id == value.port_id
            });
            if !joined {
                continue;
            }
            if best.as_ref().is_none_or(|(seq, _)| execution.seq >= *seq) {
                best = Some((execution.seq, value));
            }
        }
    }
    Ok(best.map(|(_, from)| Handed { port: input.port.clone(), from }))
}

/// Fail a run because a required input had nothing to fill it, through the one cleanup every ending
/// goes through ([`super::automation_stop::ended`]) — so the task is not left reserved by a run that
/// is over.
fn stop(tx: &WriteTx<'_>, before: AutomationRun) -> Result<Ended> {
    super::automation_stop::ended(
        tx,
        before,
        super::automation_stop::Ending::Failed(AutomationStoppedReason::NoInput),
    )
}

/// Stop a run because the agent its next step asks for is not one this machine can start, through the
/// same cleanup — the task goes back and the line on it says why.
///
fn gave_up(tx: &WriteTx<'_>, before: AutomationRun) -> Result<Ended> {
    super::automation_stop::ended(
        tx,
        before,
        super::automation_stop::Ending::Failed(AutomationStoppedReason::NoAgent),
    )
}

/// **Whether a step takes a fresh task**: one of its ways out declares a `task_take` output. Such a
/// step opens a stretch of its own, and is the only one that can finish having found none. A built-in
/// set never to leave by the way out that takes one does not (`Chooses`).
pub(crate) fn takes_a_fresh_task(def: &AutomationRunDef, exits: &[RunDefExit]) -> Result<bool> {
    let never = super::automation_builtin::never_leaves_by_def(def)?;
    Ok(exits
        .iter()
        .filter(|e| Some(e.name.as_str()) != never)
        .any(|e| e.outs.iter().any(|p| p.kind == AutomationPortKind::TaskTake)))
}

/// Begin the next stretch of a run, and close the one before it.
///
/// **The one before it is over here**, so it goes to the run log ([`WriteTx::record_round`]) — here and
/// not where it was given its `ended_at`: a stretch that handed its task back was closed then, and the
/// steps after that still belonged to it. **An older one lets its detail go** ([`let_go_of_a_round`]).
fn new_stretch(
    tx: &WriteTx<'_>,
    run_id: i64,
    before: Option<&AutomationRunTask>,
    now: Timestamp,
) -> Result<AutomationRunTask> {
    if let Some(before) = before {
        if before.ended_at.is_none() {
            let mut ended = before.clone();
            ended.ended_at = Some(now);
            ended.updated_at = now;
            crate::ops::emit_update(
                tx,
                record::automation_run_task(before),
                record::automation_run_task(&ended),
            )?;
        }
        tx.record_round(run_id, before.id);
        let_go_of_a_round(tx, run_id, before, now)?;
    }
    let stretch = AutomationRunTask {
        id: read::next_id(tx.conn(), "automation_run_task")?,
        run_id,
        seq: before.map_or(1, |b| b.seq + 1),
        task_id: None,
        started_at: Some(now),
        ended_at: None,
        role_id: None,
        incident_task_id: None,
        seat: None,
        created_at: now,
        updated_at: now,
    };
    emit_create(tx, record::automation_run_task(&stretch))?;
    Ok(stretch)
}

/// **Let the detail of one old round go from the store**, as the next round begins — the oldest round
/// before `before` that still has step executions and whose file the run log already holds. Its step
/// executions go, with their values and the files attached to them.
///
/// - **What stays** is every round row (`automation_run_task`), which the run's list by task and the
///   count of rounds stopped in a row read; every task a round passed on (`automation_run_pass`); and
///   the round under way and the one just closed, whose detail the next steps still read
///   (`latest_for`). The steps no round holds (`run_task_id` NULL) stay too: they are written and let go
///   once the run is over (`ops::automation`'s `let_rounds_of_a_finished_run_go`).
/// - **Only a round the run log holds goes.** An engine with no run log lets none go, and nor is a
///   round let go whose file is not there — one written before the run log was kept, or lost to a crash
///   after its commit. Those stay, and the next round asks of the one after them.
/// - **One round a transaction**, so what one commit writes to the change feed stays well within what
///   it keeps ([`crate::store_engine::CHANGE_FEED_RETAIN`]). A run carrying many rounds lets one go each
///   time it begins another.
/// - **A value handed on from a step that goes** keeps its value and loses where it came from: the first
///   step of a round is handed what the round before produced. A file handed on loses the file too, as
///   it hangs off the step that made it and goes with it. The run log holds the round it came from, and
///   the file's bytes.
/// - **The blobs** of the files that go are reclaimed once the commit succeeds, those no other attachment
///   points at ([`WriteTx::let_blobs_go`]).
fn let_go_of_a_round(tx: &WriteTx<'_>, run_id: i64, before: &AutomationRunTask, now: Timestamp) -> Result<()> {
    let Some(place) = tx.run_logs() else { return Ok(()) };
    let conn = tx.conn();
    let Some(run) = read::automation_run(conn, run_id)? else { return Ok(()) };
    let steps = read::automation_run_steps_of(conn, run_id)?;
    let with_detail: BTreeSet<i64> = steps.iter().filter_map(|s| s.run_task_id).collect();
    let dir = crate::run_log::dir_of(&place.runs, &run);
    let Some(round) = read::automation_run_tasks_of(conn, run_id)?
        .into_iter()
        .filter(|r| r.seq < before.seq && with_detail.contains(&r.id))
        .find(|r| dir.join(crate::run_log::round_file_name(r.seq)).exists())
    else {
        return Ok(());
    };
    let going: Vec<i64> = steps.iter().filter(|s| s.run_task_id == Some(round.id)).map(|s| s.id).collect();
    let_steps_go(tx, &going, now)?;
    Ok(())
}

/// **Let the step executions `going` go from the store** — their values, the files attached to them and
/// the executions themselves. The blobs of those files are reclaimed after the commit
/// ([`WriteTx::let_blobs_go`]). A value handed on from one of them to a step that stays keeps its value
/// and loses where it came from; a file handed on loses the file too, as it hangs off the step that made
/// it. What [`let_go_of_a_round`] and the let-go of a finished run's rounds
/// (`ops::automation`'s `let_rounds_of_a_finished_run_go`) share.
///
/// The order is what the `RESTRICT` clauses insist on: every value of the executions goes, and every
/// value naming one of them is cut loose, before any execution does.
pub(crate) fn let_steps_go(tx: &WriteTx<'_>, going: &[i64], now: Timestamp) -> Result<()> {
    let conn = tx.conn();
    for step in going {
        for value in read::automation_run_value_ids(conn, *step)? {
            tx.delete_record("automation_run_value", value)?;
        }
    }
    for value in read::automation_run_values_handed_from(conn, going)? {
        let mut cut = value.clone();
        cut.from_run_step_id = None;
        if cut.kind == AutomationPortKind::File {
            cut.attachment_id = None;
        }
        cut.updated_at = now;
        crate::ops::emit_update(tx, record::automation_run_value(&value), record::automation_run_value(&cut))?;
    }
    for step in going {
        tx.let_blobs_go(crate::ops::sweep_polymorphic(tx, AttachmentTarget::AutomationRunStep, *step)?);
        tx.delete_record("automation_run_step", *step)?;
    }
    Ok(())
}

/// Write the execution row. `seq` is the move number within the whole run, so a step the run comes back
/// to is told apart from the first visit by it. A clean-room step is given the path of its room, except
/// in a test run, which makes none and does not look for where one would go.
fn new_execution(
    tx: &WriteTx<'_>,
    run: &AutomationRun,
    def: &AutomationRunDef,
    stretch: Option<&AutomationRunTask>,
    now: Timestamp,
    rehearsing: bool,
) -> Result<AutomationRunStep> {
    let moves = read::automation_run_steps_of(tx.conn(), run.id)?;
    let run_step = AutomationRunStep {
        id: read::next_id(tx.conn(), "automation_run_step")?,
        run_id: run.id,
        run_task_id: stretch.map(|s| s.id),
        seq: moves.iter().map(|s| s.seq).max().unwrap_or(0) + 1,
        exit_id: None,
        report: String::new(),
        report_withheld: false,
        output_tail: String::new(),
        status: AutomationRunStepStatus::Running,
        started_at: Some(now),
        ended_at: None,
        exit_code: None,
        automation_version: def.automation_version,
        placement_id: def.placement_id,
        step_id: def.step_id,
        placed: String::new(),
        room: match def.clean_room && !rehearsing {
            true => crate::tmpdir::room_path()?.to_string_lossy().into_owned(),
            false => String::new(),
        },
        created_at: now,
        updated_at: now,
    };
    emit_create(tx, record::automation_run_step(&run_step))?;
    Ok(run_step)
}

/// Write down that a value was handed over — under **this step's** input it filled, since that is the
/// port the prompt spells and the one a reader asks the question with.
fn write_in(
    tx: &WriteTx<'_>,
    run_step: &AutomationRunStep,
    handed: &Handed,
    now: Timestamp,
) -> Result<AutomationRunValue> {
    let value = AutomationRunValue {
        id: read::next_id(tx.conn(), "automation_run_value")?,
        run_step_id: run_step.id,
        direction: AutomationPortDirection::In,
        // What way out it left by is the producing side's fact, and it is kept on that row. Here it
        // would answer a question nobody asks of an input.
        exit_id: None,
        port_id: handed.port.id,
        kind: handed.port.kind,
        value: handed.from.value.clone(),
        attachment_id: handed.from.attachment_id,
        task_id: handed.from.task_id,
        from_run_step_id: Some(handed.from.run_step_id),
        created_at: now,
        updated_at: now,
    };
    emit_create(tx, record::automation_run_value(&value))?;
    Ok(value)
}

// ───────────────────────── the text ─────────────────────────

/// The whole launch text, in the order the specification sets: what holds for every step — ending on
/// the task the run is working, once one has been taken ([`working_on`]), and on a step nobody is
/// watching, that nobody is ([`UNWATCHED`]) — then what holds for this one, then what it is being
/// asked to do, and last how to hand the work back.
///
/// **English, like every other sentence this crate writes.** The words that carry the work — the
/// prompt — is the person's own and arrives in whatever language it was written in; what is added
/// around it, the preamble included, is the frame.
fn compose(
    tx: &WriteTx<'_>,
    def: &AutomationRunDef,
    exits: &[RunDefExit],
    handed: &[Handed],
    start: Option<&StartHanded>,
    stretch: Option<&AutomationRunTask>,
) -> Result<String> {
    let mut out = String::new();
    let mut preamble = crate::agents::preamble(crate::config::Paths::command_name());
    if let Some(task) = stretch.and_then(|s| s.task_id) {
        preamble.push_str(&format!("\n\n{}", working_on(task)));
    }
    if !def.interactive {
        preamble.push_str(&format!("\n\n{UNWATCHED}"));
    }
    push_block(&mut out, &preamble);
    let parts = TaskParts { notes: def.show_notes, decisions: def.show_decisions, comments: def.show_comments };
    if parts.any() {
        if let Some(task) = stretch.and_then(|s| s.task_id) {
            push_block(&mut out, &the_task(tx, task, parts)?);
        }
    }
    if def.show_history {
        if let Some(story) = story_so_far(tx, stretch)? {
            push_block(&mut out, &story);
        }
    }
    if let Some(start) = start {
        push_block(&mut out, &from_the_trigger(start));
    }
    if !handed.is_empty() {
        let lines: Vec<String> = handed.iter().map(|h| format!("- {}", one_value(h))).collect();
        push_block(&mut out, &format!("## What you have been handed\n\n{}", lines.join("\n")));
    }
    let cfg: Vec<RunDefCfg> = serde_json::from_str(&def.cfg).map_err(Error::from)?;
    if !cfg.is_empty() {
        let lines: Vec<String> = cfg.iter().map(|c| format!("- {}", one_setting(c))).collect();
        push_block(&mut out, &format!("## Your settings\n\n{}", lines.join("\n")));
    }
    push_block(&mut out, &format!("## What to do\n\n{}", def.prompt.as_deref().unwrap_or("").trim()));
    push_block(&mut out, &handing_back(exits, &choices_for(tx, def)?));
    Ok(out)
}

/// The heading of the block [`from_the_trigger`] writes.
const START_HEADING: &str = "## What the trigger that started this run handed on";

/// **What the trigger that started the run handed on**, as the block the step the run starts at is told
/// (`AMB-D-1133`): each part under a heading of its own, left out where none was handed — the data
/// laid out as JSON, and each file on a line of its own, in the shape `task show` lists attachments in.
fn from_the_trigger(start: &StartHanded) -> String {
    let mut out = String::from(START_HEADING);
    if let Some(title) = &start.title {
        out.push_str(&format!("\n\n### Title\n\n{}", title.trim()));
    }
    if let Some(notes) = &start.notes {
        out.push_str(&format!("\n\n### Notes\n\n{}", notes.trim()));
    }
    if let Some(data) = &start.data {
        let laid_out = serde_json::from_str::<serde_json::Value>(data)
            .ok()
            .and_then(|value| serde_json::to_string_pretty(&value).ok())
            .unwrap_or_else(|| data.trim().to_string());
        out.push_str(&format!("\n\n### Data\n\n```json\n{laid_out}\n```"));
    }
    if !start.files.is_empty() {
        let lines: Vec<String> = start
            .files
            .iter()
            .map(|a| format!("- {}", a.listed_as(&idref::render(RefKind::Attachment, a.id))))
            .collect();
        out.push_str(&format!("\n\n### Files\n\n{}", lines.join("\n")));
    }
    out
}

/// The lines one output may say, keyed by (way out, output) as the step keys them.
type Choices = ((i64, i64), Vec<String>);

/// **What each of this step's outputs may say, where a built-in reading it offers a closed set** — the
/// classification the built-in that files a task takes from the step before it, on the axes its
/// placement offers (`AMB-D-971`). Keyed by (way out, output) as the step keys them; each entry is the
/// lines [`handing_back`] shows under that output.
///
/// Read off the version the run points at, so it follows the wires the run goes by: a step that reads
/// [`super::automation_builtin_make::CHOSEN`] from one of this step's outputs is what makes that output
/// one with a closed set.
fn choices_for(tx: &WriteTx<'_>, def: &AutomationRunDef) -> Result<Vec<Choices>> {
    use super::automation_builtin_make::{choosable, AI_AXES, CHOSEN};
    let conn = tx.conn();
    let (Some(placement_id), Some(step_id)) = (def.placement_id, def.step_id) else {
        return Ok(Vec::new());
    };
    let Some(run) = read::automation_run(conn, def.run_id)? else {
        return Ok(Vec::new());
    };
    let mut out: Vec<Choices> = Vec::new();
    for reader in super::automation_run::current_defs(conn, def.run_id)? {
        if reader.builtin.as_deref() != Some(super::automation_builtin_make::MAKE_TASK.key) {
            continue;
        }
        let ins: Vec<RunDefIn> = serde_json::from_str(&reader.ins).map_err(Error::from)?;
        let cfg: Vec<RunDefCfg> = serde_json::from_str(&reader.cfg).map_err(Error::from)?;
        let Some(axes) = cfg.iter().find(|c| c.name == AI_AXES).and_then(|c| c.value.as_deref()) else {
            continue;
        };
        let lines = choosable(conn, run.project_id, axes)?;
        if lines.is_empty() {
            continue;
        }
        for input in ins.iter().filter(|i| i.port.name == CHOSEN) {
            for source in &input.from {
                if source.placement_id != placement_id || source.step_id != step_id {
                    continue;
                }
                let Some(exit_id) = source.exit_id else { continue };
                if !out.iter().any(|(key, _)| *key == (exit_id, source.port_id)) {
                    out.push(((exit_id, source.port_id), lines.clone()));
                }
            }
        }
    }
    Ok(out)
}

/// Said to a step that is not interactive: nobody is in its terminal, so a question asked there stops
/// the run instead of being answered.
const UNWATCHED: &str = "Nobody is watching this step. A question written in this terminal gets no answer.";

/// **The task this run is on**, written at the end of the preamble (`AMB-T-5413`).
///
/// It is written at every launch rather than carried along a wire, so a step knows its task wherever it
/// is placed and nobody has to join anything for it. The step that takes the task is not told one:
/// it opens a stretch of its own, and the stretch has no task until that step takes it.
fn working_on(task: i64) -> String {
    format!("The task this run is working on now is AMB-T-{task}.")
}

/// Which parts of the task the run is on a step is handed — each on a switch of its own, all three on
/// unless somebody turns one off.
#[derive(Clone, Copy)]
struct TaskParts {
    notes: bool,
    decisions: bool,
    comments: bool,
}

impl TaskParts {
    fn any(self) -> bool {
        self.notes || self.decisions || self.comments
    }
}

/// **The task this run is on, as the store holds it when the step opens** (`AMB-D-965`): its title, then
/// those of its notes, the decisions linked to it and its comments the step is handed, each whole and
/// oldest first, and the files attached to it — one line each, the shape `task show` lists them in.
///
/// It is written here so the step does not spend its first turns fetching it with `task show`,
/// `decision show` and `comment list` — and cannot forget to. What a task that this one depends on
/// left in the code is not here: reading that stays the agent's work.
fn the_task(tx: &WriteTx<'_>, task_id: i64, parts: TaskParts) -> Result<String> {
    let conn = tx.conn();
    let task = read::task(conn, task_id)?.ok_or_else(|| not_found("task", task_id))?;
    let mut out = format!("## The task this run is on\n\n**AMB-T-{}** — {}", task.id, task.title.trim());
    if parts.notes && !task.notes.trim().is_empty() {
        out.push_str(&format!("\n\n### Its notes\n\n{}", task.notes.trim()));
    }
    let mut decisions = Vec::new();
    for linked in if parts.decisions { read::decisions_for_task(conn, task_id)? } else { Vec::new() } {
        let body = read::decision(conn, linked.id)?.map(|d| d.body).unwrap_or_default();
        decisions.push(format!(
            "**AMB-D-{}** — {} ({})\n\n{}",
            linked.id,
            linked.title.trim(),
            linked.status,
            body.trim()
        ));
    }
    if !decisions.is_empty() {
        out.push_str(&format!("\n\n### The decisions linked to it\n\n{}", decisions.join("\n\n")));
    }
    // What is attached to the task itself — the files work is handed over with (`task attach`). Not
    // behind a switch of its own: a line per file is cheap, and a step told to work from this block
    // rather than `task show` has no other way to learn the task carries one.
    let mut attachments = Vec::new();
    for id in read::live_attachment_ids_for_target(conn, AttachmentTarget::Task, task_id)? {
        if let Some(a) = read::attachment(conn, id)? {
            attachments.push(format!("- {}", a.listed_as(&idref::render(RefKind::Attachment, a.id))));
        }
    }
    if !attachments.is_empty() {
        out.push_str(&format!("\n\n### Its attachments\n\n{}", attachments.join("\n")));
    }
    let mut comments = Vec::new();
    for id in if parts.comments { read::task_comment_ids(conn, task_id)? } else { Vec::new() } {
        let Some(comment) = read::task_comment(conn, id)? else {
            continue;
        };
        let who = match comment.author_kind {
            Some(crate::model::ActorKind::Ai) => "AI",
            _ => "human",
        };
        let when = comment.posted_at.unwrap_or(comment.created_at).to_rfc3339_z();
        comments.push(format!("**AMB-TC-{}** — {who}, {when}\n\n{}", comment.id, comment.text.trim()));
    }
    if !comments.is_empty() {
        out.push_str(&format!("\n\n### Its comments, oldest first\n\n{}", comments.join("\n\n")));
    }
    Ok(out)
}

/// Add one block, with a blank line between it and whatever came before. An empty one is left out
/// rather than left as a gap: a step handed no documents and no values should read as one with
/// nothing to say about them, not as one with white space where they would have gone.
fn push_block(out: &mut String, block: &str) {
    if block.trim().is_empty() {
        return;
    }
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(block.trim_end());
}

/// What the run has done on **this task** so far — one line per step that has already reported, in the
/// order they ran.
///
/// The first line of a report and no more: a step is being told what happened, not handed every word of
/// it. The whole report stays on the execution row for whoever reads the run back.
fn story_so_far(tx: &WriteTx<'_>, stretch: Option<&AutomationRunTask>) -> Result<Option<String>> {
    let conn = tx.conn();
    let Some(stretch) = stretch else {
        return Ok(None);
    };
    let mut lines = Vec::new();
    for execution in read::automation_run_steps_of_task(conn, stretch.id)? {
        if execution.status == AutomationRunStepStatus::Running {
            continue;
        }
        let def = super::automation_run::def_of(conn, &execution)?;
        let left_by = def.as_ref().and_then(|d| exit_in(d, execution.exit_id));
        let name = def.map(|d| d.name).unwrap_or_else(|| "a step".to_string());
        let first = execution.report.lines().next().unwrap_or("").trim().to_string();
        let said = match first.is_empty() {
            true => String::new(),
            false => format!(": {first}"),
        };
        lines.push(format!("{}. {name} — left through {}{said}", execution.seq, left_by.as_deref().map_or_else(|| "no way out".to_string(), named)));
    }
    if lines.is_empty() {
        return Ok(None);
    }
    Ok(Some(format!("## What has happened so far\n\n{}", lines.join("\n"))))
}

/// The name of the way out an execution left by, read from the step it ran as its version holds it — the
/// live row may have been renamed or deleted since. `None` where it left by none, or by one the step
/// does not hold.
fn exit_in(def: &AutomationRunDef, exit_id: Option<i64>) -> Option<String> {
    let exits: Vec<RunDefExit> = serde_json::from_str(&def.exits).ok()?;
    exits.into_iter().find(|e| Some(e.id) == exit_id).map(|e| e.name)
}

/// How a way out is spoken of in a sentence: by its name, and the error one as what it is.
fn named(exit: &str) -> String {
    match exit {
        ERROR_EXIT => "the error way out".to_string(),
        name => format!("\"{name}\""),
    }
}

/// One handed value on one line. What is worth printing is the kind's to say: a value is its text, a
/// file and a task are named by what they point at, since the text of neither is in the row.
fn one_value(handed: &Handed) -> String {
    let name = &handed.port.name;
    match handed.port.kind {
        AutomationPortKind::Value => {
            format!("{name}: {}", handed.from.value.as_deref().unwrap_or(""))
        }
        AutomationPortKind::File => match handed.from.attachment_id {
            Some(id) => format!("{name}: the file attached as AMB-ATT-{id}"),
            None => format!("{name}: a file that was not kept"),
        },
        AutomationPortKind::TaskTake | AutomationPortKind::TaskMake => {
            match handed.from.task_id {
                Some(id) => format!("{name}: AMB-T-{id}"),
                None => format!("{name}: a task that is gone"),
            }
        }
    }
}

/// One setting on one line: its name, and the answer written for the spot this step was placed at.
///
/// **A task filter is written as the command that lists what it means.** The agent reads the queue with
/// `task list` anyway, and an expression it can pass along as it stands is one it cannot mistranscribe.
/// The order is always spelled, the default included: a list without one comes back in the board's own
/// order, and "the top one" would then be whichever task somebody last dragged up.
/// It is joined with `=`, because a descending order starts with `-` and would otherwise be read as an
/// option of its own.
/// It ends on `--actor ai`: `task list` draws its reach from the facet, and the step is told to run the
/// line as it stands (`AMB-D-408`).
/// Every other kind is the text of its answer. A setting nobody answered says so, rather than being left
/// out: a prompt that names it would otherwise be pointing at nothing.
fn one_setting(cfg: &RunDefCfg) -> String {
    let name = &cfg.name;
    let Some(value) = cfg.value.as_deref() else {
        return format!("{name}: not answered");
    };
    match (cfg.kind, taskfilter_expr(value)) {
        (AutomationCfgKind::TaskFilter, Some(expr)) => {
            let cli = crate::config::Paths::command_name();
            let sort = taskfilter_sort(value);
            format!("{name}: the tasks `{cli} task list --filter \"{expr}\" --sort={sort} --actor ai` lists, in that order")
        }
        _ => format!("{name}: {}", unquoted(value)),
    }
}

/// How to hand the work back: the ways out this step may leave through, what each of them is declared
/// to carry, and the one thing every step owes. Each way out is listed with the id `step-done --exit`
/// takes, and each output with the id `step-out` takes (`AMB-D-961`) — a name is what a person reads,
/// and the id is what cannot be mistyped. An output is one way out's: two ways out may each declare
/// one of the same name, and the id is what says which of them a value is put down on.
///
/// **The error way out is named but not offered.** It is where a step that fell over goes, and a step
/// choosing it on purpose is saying it failed — which is a real answer, and a different one from
/// leaving through a way out somebody drew for the case. The outputs Amenbo fills on it are not listed:
/// how the step fell over is the run's to write, and `step-out` refuses them (`AMB-D-1234`).
///
/// **The command is named per kind, and only for the kinds this step declares.** There is no one verb
/// that puts every kind down: the task the run is about is taken by a built-in, which reserves and
/// declares it in one act ([`crate::ops::automation_report::take`]), and nothing a step types takes it
/// (`AMB-D-964`). So that kind is said to be none of the step's, rather than left for the agent to find
/// a command for — an agent does what the text says (`AMB-T-5279`).
///
/// **Every command it names carries `--actor ai`.** Both verbs use the facet, and nothing hands one to
/// the step: it is declared on the command line or not at all (`AMB-D-408`). A line without it is
/// refused with `facet_required` when typed as it stands, which is what an agent does.
fn handing_back(exits: &[RunDefExit], choices: &[Choices]) -> String {
    let cli = crate::config::Paths::command_name();
    let mut lines = vec![format!("## How to hand your work back\n")];
    lines.push(format!(
        "Say which way out you took, and what you are handing on, with `{cli} automation`. \
         The run reads nothing else you write."
    ));
    lines.push(String::new());
    for exit in exits {
        let outs = match yours(exit).is_empty() {
            true => "nothing to hand on".to_string(),
            false => yours(exit)
                .into_iter()
                .map(|p| match p.required {
                    true => format!("`{}` {} ({}, required)", p.id, p.name, p.kind.as_str()),
                    false => format!("`{}` {} ({})", p.id, p.name, p.kind.as_str()),
                })
                .collect::<Vec<_>>()
                .join(", "),
        };
        lines.push(format!("- `--exit {}` — {} — {outs}", exit.id, named(&exit.name)));
        for port in yours(exit) {
            let Some((_, offered)) = choices.iter().find(|(key, _)| *key == (exit.id, port.id)) else {
                continue;
            };
            lines.push(format!(
                "  - `{}` {} takes one `axis=value` a line, one value on each axis you choose on, and \
                 only these — anything else is refused:",
                port.id, port.name
            ));
            for line in offered {
                lines.push(format!("    - {line}"));
            }
        }
    }
    let kinds: BTreeSet<AutomationPortKind> =
        exits.iter().flat_map(|e| yours(e).into_iter().map(|p| p.kind)).collect();
    if !kinds.is_empty() {
        lines.push(String::new());
        lines.push(
            "Put down the ones listed under the way out you take, by the id in front of each, before \
             you finish:"
                .to_string(),
        );
        for kind in &kinds {
            lines.push(match kind {
                AutomationPortKind::Value => {
                    format!("- a value — `{cli} automation step-out <id>=<value> --actor ai`")
                }
                AutomationPortKind::File => {
                    format!("- a file — `{cli} automation step-out <id> --file <path> --actor ai`")
                }
                // A built-in takes it (`AMB-D-964`): there is no command for it here, `out` included.
                AutomationPortKind::TaskTake => "- the task the run works — not yours to put down: a \
                     built-in takes it, and no command here does. Leave by a way out that does not \
                     declare it."
                    .to_string(),
                AutomationPortKind::TaskMake => format!(
                    "- a task you raised along the way — `{cli} automation step-out <id>=<task> --actor ai`. It is \
                     not the task this run is working: nothing reserves it, and whoever comes to it \
                     next picks it up."
                ),
            });
        }
    }
    lines.push(String::new());
    lines.push(format!(
        "Then finish with `{cli} automation step-done --exit <id> --report - --actor ai`, the id being the way out's \
         from the list above. A report is owed whichever way out you take."
    ));
    lines.join("\n")
}

/// **The outputs of a way out the step puts down itself** — all but the ones Amenbo fills on the error way
/// out (`AMB-D-1234`).
fn yours(exit: &RunDefExit) -> Vec<&RunDefPort> {
    exit.outs.iter().filter(|p| p.fills.is_none()).collect()
}

/// **Where each file the clean-room step deals with lies in its room** — the names the files are given
/// in the folder the step runs in, against the names its definition gives them (`AMB-D-1229`).
///
/// The names are chosen outside [`clean_room_prompt`]: a launch puts the files in the room under names
/// of its own, while a rehearsal, which makes no room, shows names that stand in for them. Either way
/// the sentences are the same.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoomNames {
    /// Each file the step is handed to read, in the order it is listed.
    pub read: Vec<RoomFile>,
    /// The file the step writes the name of the way out it takes to.
    pub exit: String,
    /// The file each output is written to.
    pub outs: Vec<RoomOut>,
}

/// One file the step is handed to read: the name its definition gives it, and its name in the room.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomFile {
    pub name: String,
    pub room: String,
}

/// The file one output is written to, keyed by (way out, output) as the step keys them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomOut {
    pub exit_id: i64,
    pub port_id: i64,
    pub room: String,
}

/// **The names a clean-room step's room gives its files** — each file put down in it at the path
/// [`super::automation_room::Room`] chose, each file output at the path the step decided for it
/// ([`RunDefPort::room_path`], `AMB-D-1240`), and a name of Amenbo's own for the file it names its way out
/// in and for each value output — `exit.txt` and `out-<n>.txt`, numbered on where one would overlap a
/// path the step decided ([`super::automation_room::free_name`]). Only the outputs of the ways out but
/// the error one are named. A test run names them the same.
///
/// **A file output that rewrites a file of the room is read from that file's path** ([`rewritten_path`],
/// `AMB-D-1245`): whatever lies there when the step ends is the output, changed or not, and nothing
/// there is an output not written. Outputs of different ways out may name the same file.
///
/// Everything put down is listed as something to read, the inputs first: the agent sees no other way to
/// know what they are. `ins` are the step's inputs as its definition declares them, whether or not each
/// stands ready.
fn room_names_for(
    def: &AutomationRunDef,
    ins: &[RunDefIn],
    room: &super::automation_room::Room,
    exits: &[RunDefExit],
) -> Result<RoomNames> {
    use super::automation_room::{decided_path, free_name};
    let step = def.name.as_str();
    let reads = def.read_files();
    let exits: Vec<&RunDefExit> = exits.iter().filter(|e| e.name != ERROR_EXIT).collect();
    let read = room.files.iter().map(|f| RoomFile { name: f.name.clone(), room: f.placed_as.clone() }).collect();
    let mut outs = Vec::new();
    for way in &exits {
        for port in &way.outs {
            let room = match (port.kind, port.rewrites) {
                (AutomationPortKind::File, Some(rewrites)) => Some(rewritten_path(step, rewrites, ins, &reads)?),
                (AutomationPortKind::File, None) => {
                    let said = format!("the output '{}' of the way out '{}'", port.name, way.name);
                    Some(decided_path(port.room_path.as_deref(), step, &said)?)
                }
                _ => None,
            };
            outs.push((way.id, port.id, room));
        }
    }
    // The paths decided are all taken before Amenbo names a file, so none of its names overlaps one.
    let mut taken: Vec<String> = room.files.iter().map(|f| f.placed_as.clone()).collect();
    taken.extend(outs.iter().filter_map(|(_, _, room)| room.clone()));
    let exit = free_name("exit", ".txt", &mut taken);
    let outs = outs
        .into_iter()
        .enumerate()
        .map(|(n, (exit_id, port_id, room))| {
            let room = room.unwrap_or_else(|| free_name(&format!("out-{}", n + 1), ".txt", &mut taken));
            RoomOut { exit_id, port_id, room }
        })
        .collect();
    Ok(RoomNames { read, exit, outs })
}

/// **The path inside the room of the file an output rewrites** (`AMB-D-1245`): the path the step
/// decided for the input or the file to read it names. Read off the definition, not off what was put
/// down, so an input that may go without and did not come still names where the agent may write it.
fn rewritten_path(
    step: &str,
    rewrites: AutomationRewrite,
    ins: &[RunDefIn],
    reads: &[RunDefFile],
) -> Result<String> {
    use super::automation_room::decided_path;
    let (decided, said) = match rewrites {
        AutomationRewrite::Input(id) => {
            let input = ins.iter().find(|one| one.port.id == id);
            (input.and_then(|one| one.port.room_path.as_deref()), input.map(|one| format!("the input '{}'", one.port.name)))
        }
        AutomationRewrite::File(id) => {
            let file = reads.iter().find(|one| one.id == id);
            (file.and_then(|one| one.room_path.as_deref()), file.map(|one| format!("the file '{}'", one.name)))
        }
    };
    let Some(said) = said else {
        return Err(Error::invalid(format!(
            "step '{step}' has an output that rewrites a {} it no longer has — save the automation again",
            match rewrites {
                AutomationRewrite::Input(_) => "input",
                AutomationRewrite::File(_) => "file to read",
            }
        )));
    };
    decided_path(decided, step, &said)
}

/// **What a clean-room step is told**: the person's prompt, and after it the fixed sentences Amenbo
/// writes from the step's definition ([`clean_room_frame`]). Nothing else — no preamble, no task, no
/// story so far, nothing handed and no settings (`AMB-D-1229`, `AMB-D-1225`).
pub fn clean_room_prompt(
    tx: &WriteTx<'_>,
    def: &AutomationRunDef,
    exits: &[RunDefExit],
    names: &RoomNames,
) -> Result<String> {
    let mut out = String::new();
    push_block(&mut out, def.prompt.as_deref().unwrap_or("").trim());
    push_block(&mut out, &clean_room_frame(exits, &choices_for(tx, def)?, names));
    Ok(out)
}

/// **The fixed sentences a clean-room step is told after its prompt** (`AMB-D-1229`): which files to
/// read, the ways out and the file the one taken is named in, and the file each output of each way out
/// is written to. Only what holds the run's structure together: no role, tone or language is asked for.
///
/// **English, like [`handing_back`]**, and the names of the ways out and outputs as the person wrote
/// them. `Read:` is left out where the step is handed nothing to read, and the `Write` part where no way
/// out declares an output. The error way out is not offered: a step leaves by it by failing, not by
/// naming it. An output with a closed set lists its lines under it, as [`handing_back`] does
/// (`AMB-D-971`).
///
/// **A file output that rewrites a file put down in the room is told by the same path under `Read:` and
/// under `Write`** (`AMB-D-1245`), with a word that the file there is edited in place: the agent then reads
/// it and changes only what wants changing, rather than writing it anew. A source that was not put down
/// (an optional input nothing came to) is not under `Read:`, and its output reads as any other.
fn clean_room_frame(exits: &[RunDefExit], choices: &[Choices], names: &RoomNames) -> String {
    let exits: Vec<&RunDefExit> = exits.iter().filter(|e| e.name != ERROR_EXIT).collect();
    let mut lines =
        vec!["---".to_string(), String::new(), "The files below are in the current folder.".to_string()];
    if !names.read.is_empty() {
        lines.push(String::new());
        lines.push("Read:".to_string());
        for file in &names.read {
            lines.push(format!("- {}: {}", file.name, file.room));
        }
    }
    lines.push(String::new());
    let ways: Vec<&str> = exits.iter().map(|e| e.name.as_str()).collect();
    lines.push(format!(
        "Ways out: {}. When you finish, write the name of the one you take, and nothing else, to {}.",
        ways.join(", "),
        names.exit
    ));
    let mut writes = Vec::new();
    for exit in &exits {
        for port in &exit.outs {
            let Some(to) = names.outs.iter().find(|o| (o.exit_id, o.port_id) == (exit.id, port.id)) else {
                continue;
            };
            let kind = match port.required {
                true => format!("{}, required", port.kind.as_str()),
                false => port.kind.as_str().to_string(),
            };
            let in_place = port.rewrites.is_some() && names.read.iter().any(|f| f.room == to.room);
            let how = match in_place {
                true => ", by editing the file already there in place",
                false => "",
            };
            writes.push(format!("- {}: {} ({kind}) to {}{how}", exit.name, port.name, to.room));
            if let Some((_, offered)) = choices.iter().find(|(key, _)| *key == (exit.id, port.id)) {
                writes.push(
                    "  - one `axis=value` a line, one value on each axis you choose on, and only these:".to_string(),
                );
                for line in offered {
                    writes.push(format!("    - {line}"));
                }
            }
        }
    }
    if !writes.is_empty() {
        lines.push(String::new());
        lines.push("Write, for the way out you take (a value is written as the value alone):".to_string());
        lines.extend(writes);
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::test_support::open;
    use crate::model::{
        ActorKind, Automation, AutomationAction, AutomationPictureOwner, AutomationPlacement,
    };
    use crate::ops::automation::{self, EdgeTarget, NewAutomation};
    use crate::ops::automation_run::{launch_past_the_task_checks as launch, Launcher};
    use crate::ops::test_support::{mk_exit, mk_in, mk_out, mk_placed, mk_project, with_tx};

    /// The picture every test here starts from: a spot that takes a task and hands a note on through
    /// "found", and a second spot that is wired to read that note. Both ways out of both are decided,
    /// so it launches as it stands.
    struct Picture {
        automation: Automation,
        first_action: AutomationAction,
        first: AutomationPlacement,
        second_action: AutomationAction,
        second: AutomationPlacement,
    }

    fn picture(tx: &WriteTx<'_>, required_in: bool, wired: bool) -> Picture {
        let project = mk_project(tx, "amenbo");
        let automation = automation::add(
            tx,
            project,
            NewAutomation { name: "1件やりきる".into(), notes: String::new(), failures_to: Some(crate::model::FailuresTo::Human) },
        )
        .expect("add automation");
        let (first_action, first) = mk_placed(tx, &automation, "調べる", "look at it", "claude");
        let (second_action, second) =
            mk_placed(tx, &automation, "直す", "fix what the note says", "claude");

        // The first spot takes the task on its done way out, and hands a note on through "found".
        mk_out(tx, &first_action, None, "タスク", AutomationPortKind::TaskTake, true);
        mk_exit(tx, &first_action, "found");
        mk_out(tx, &first_action, Some("found"), "note", AutomationPortKind::Value, false);
        mk_in(tx, &second_action, "note", AutomationPortKind::Value, required_in);
        if wired {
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
        }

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
        Picture { automation, first_action, first, second_action, second }
    }

    fn a_run(tx: &WriteTx<'_>, automation: &Automation) -> AutomationRun {
        let startable = vec!["claude".to_string(), "claude-code".to_string()];
        let by = Launcher {
            default_agent: None,
            startable: Some(&startable),
            models: crate::ops::automation_run::nothing_asked(),
            workspace_open: Some(true),
            by: Some(ActorKind::Ai),
        };
        launch(tx, automation.id, &by).expect("launch")
    }

    /// The step of one spot as the run reads it, off the version it points at.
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

    fn ready(opened: Opened) -> Opening {
        match opened {
            Opened::Ready(opening) => *opening,
            Opened::Stopped { missing, .. } => panic!("stopped for {missing:?}"),
            Opened::NoAgent { agent, .. } => panic!("cannot start {agent}"),
            Opened::Carried { .. } | Opened::Waiting { .. } | Opened::LeftToWait { .. } | Opened::LetGo { .. } | Opened::Holding { .. } => panic!("not a built-in"),
            Opened::LeftTaskOpen { .. } => panic!("left a task open"),
            Opened::Script(_) => panic!("not a script"),
            Opened::WaitsForRoom { .. } => panic!("not kept out of an action"),
        }
    }

    /// Finish a step execution the way the report will: the way out it left through, the report it
    /// wrote, and one value on that way out.
    fn reported(tx: &WriteTx<'_>, run_step: &AutomationRunStep, exit: &str, report: &str, note: &str) {
        let now = Timestamp::now();
        let mut done = run_step.clone();
        done.exit_id = crate::ops::test_support::way_out(tx, run_step.id, exit);
        done.report = report.to_string();
        done.status = AutomationRunStepStatus::Done;
        done.ended_at = Some(now);
        done.updated_at = now;
        crate::ops::emit_update(
            tx,
            record::automation_run_step(run_step),
            record::automation_run_step(&done),
        )
        .expect("finish");
        let value = AutomationRunValue {
            id: read::next_id(tx.conn(), "automation_run_value").expect("id"),
            run_step_id: run_step.id,
            direction: AutomationPortDirection::Out,
            exit_id: done.exit_id,
            port_id: crate::ops::test_support::out_port(tx, run_step.id, done.exit_id, "note"),
            kind: AutomationPortKind::Value,
            value: Some(note.to_string()),
            attachment_id: None,
            task_id: None,
            from_run_step_id: None,
            created_at: now,
            updated_at: now,
        };
        emit_create(tx, record::automation_run_value(&value)).expect("out value");
    }

    #[test]
    fn the_entry_step_opens_a_stretch_and_is_the_first_move() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let run = a_run(tx, &p.automation);
            let opening = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));

            assert_eq!(opening.run_step.seq, 1, "the first move of the run");
            assert_eq!(opening.run_step.status, AutomationRunStepStatus::Running);
            let stretch = read::automation_run_task_last(tx.conn(), run.id)
                .expect("read")
                .expect("a stretch was opened");
            assert_eq!(stretch.seq, 1);
            assert_eq!(opening.run_step.run_task_id, Some(stretch.id));
            assert_eq!(stretch.task_id, None, "nothing has handed a task over yet");
        });
    }

    /// **A write on a run handed the definitions it reads assembles none inside its transaction**
    /// ([`crate::ops::automation_run::DefsTaken`]) — opening a step and reporting it, as the store's
    /// writes on a run do. Handed nothing, opening the next step assembles them inside.
    #[test]
    fn a_write_handed_its_definitions_assembles_none_inside_the_transaction() {
        use crate::ops::automation_run::{assembled_in_a_transaction, take_defs};
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let run = a_run(tx, &p.automation);
            let at = def_of(tx, &run, &p.first).key();

            let taken = take_defs(tx.conn(), run.id).expect("take");
            let before = assembled_in_a_transaction();
            let first = taken.hand_in(|| ready(open(tx, run.id, at, None).expect("open")));
            assert_eq!(assembled_in_a_transaction(), before, "the open assembled nothing");

            let exit = crate::ops::test_support::way_out(tx, first.run_step.id, "found");
            let taken = take_defs(tx.conn(), run.id).expect("take");
            let before = assembled_in_a_transaction();
            let _next = taken.hand_in(|| {
                crate::ops::automation_report::done(tx, first.run_step.id, exit, "Alice looked").expect("done")
            });
            assert_eq!(assembled_in_a_transaction(), before, "the report assembled nothing");

            let at = def_of(tx, &run, &p.second).key();
            let before = assembled_in_a_transaction();
            ready(open(tx, run.id, at, None).expect("open the second"));
            assert!(assembled_in_a_transaction() > before, "handed nothing, the open assembles inside");
        });
    }

    /// **A round goes to the run log when the next one begins** — with every step it walked, their
    /// reports and values, and the steps they ran as the run read them — and not before.
    #[test]
    fn a_round_is_gathered_for_the_run_log_when_the_next_one_begins() {
        crate::ops::test_support::with_tx_keeping_runs(|tx| {
            let p = picture(tx, false, true);
            let run = a_run(tx, &p.automation);
            let first = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
            reported(tx, &first.run_step, "found", "Alice looked", "the note");
            let second = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
            assert!(tx.queued_rounds().is_empty(), "the round is not over while nothing has begun after it");

            ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open again"));

            let rounds = tx.queued_rounds();
            assert_eq!(rounds.len(), 1);
            let round = &rounds[0];
            assert_eq!(round.run.id, run.id);
            let closed = round.round.as_ref().expect("a round");
            assert_eq!(closed.seq, 1);
            assert!(closed.ended_at.is_some(), "written as it stood once closed");
            let reports: Vec<&str> = round.steps.iter().map(|s| s["step"]["report"].as_str().unwrap()).collect();
            assert_eq!(reports, vec!["Alice looked", ""]);
            assert_eq!(round.steps[0]["values"][0]["value"], serde_json::json!("the note"));
            let mut defs: Vec<RunDefKey> = round.defs.iter().map(|d| d.key()).collect();
            let mut used = vec![first.run_def.key(), second.run_def.key()];
            defs.sort();
            used.sort();
            assert_eq!(defs, used);
        });
    }

    /// [`with_tx`], on an engine whose run log is a real folder of its own, cleared before and after.
    fn in_a_run_log(name: &str, f: impl FnOnce(&WriteTx<'_>)) {
        let base = std::env::temp_dir().join(format!("amenbo-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let mut engine = crate::ops::test_support::new_engine();
        engine.keep_run_logs_in(crate::run_log::Place { runs: base.join("runs"), blobs: base.join("blobs") });
        {
            let tx = engine.write().expect("write transaction");
            f(&tx);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Write the rounds gathered so far to the run log, as the commit would.
    fn written(tx: &WriteTx<'_>) {
        if let Some(place) = tx.run_logs().cloned() {
            for round in tx.queued_rounds() {
                crate::run_log::write(&place, &round);
            }
        }
    }

    /// One round of the picture: the first spot, which opens it and hands a note on, then the second.
    fn a_round(tx: &WriteTx<'_>, p: &Picture, run: &AutomationRun) -> (AutomationRunStep, AutomationRunStep) {
        let first = ready(open(tx, run.id, def_of(tx, run, &p.first).key(), None).expect("open the first"));
        reported(tx, &first.run_step, "found", "Alice looked", "the note");
        let second = ready(open(tx, run.id, def_of(tx, run, &p.second).key(), None).expect("open the second"));
        (first.run_step, second.run_step)
    }

    /// The step executions of a run still in the store.
    fn steps_left(tx: &WriteTx<'_>, run: &AutomationRun) -> Vec<i64> {
        read::automation_run_steps_of(tx.conn(), run.id).expect("steps").into_iter().map(|s| s.id).collect()
    }

    /// **The third round lets the first one's detail go** — its step executions, their values and the
    /// files attached to them — once the run log holds it. Every round row stays, as does the task a
    /// round passed on and the detail of the second and third. No copy of the definition is written.
    #[test]
    fn the_third_round_lets_the_first_ones_detail_go() {
        in_a_run_log("let-go", |tx| {
            let p = picture(tx, false, true);
            let run = a_run(tx, &p.automation);
            let (a1, b1) = a_round(tx, &p, &run);
            written(tx);
            crate::ops::attachment::add_url(
                tx,
                AttachmentTarget::AutomationRunStep,
                b1.id,
                "https://example.com/round-1",
                None,
                ActorKind::Ai,
            )
            .expect("a file on the first round");
            let blob = "deadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef";
            crate::ops::attachment::add_blob(tx, AttachmentTarget::AutomationRunStep, b1.id, blob, "notes.txt", None, 1, ActorKind::Ai)
                .expect("a blob on the first round");
            let round_1 = read::automation_run_task_last(tx.conn(), run.id).expect("read").expect("round 1");
            let now = Timestamp::now();
            let pass = crate::model::AutomationRunPass {
                id: read::next_id(tx.conn(), "automation_run_pass").expect("id"),
                run_id: run.id,
                run_task_id: round_1.id,
                to_role_id: None,
                task_id: None,
                placement_id: Some(p.first.id),
                created_at: now,
                updated_at: now,
            };
            emit_create(tx, record::automation_run_pass(&pass)).expect("a task passed on");

            let (a2, b2) = a_round(tx, &p, &run);
            written(tx);
            assert_eq!(steps_left(tx, &run), vec![a1.id, b1.id, a2.id, b2.id], "the round just closed stays");
            // The first step of a round is handed what the round before produced.
            let from_before = AutomationRunValue {
                id: read::next_id(tx.conn(), "automation_run_value").expect("id"),
                run_step_id: a2.id,
                direction: AutomationPortDirection::In,
                exit_id: None,
                port_id: 1,
                kind: AutomationPortKind::Value,
                value: Some("Bob's note".into()),
                attachment_id: None,
                task_id: None,
                from_run_step_id: Some(a1.id),
                created_at: now,
                updated_at: now,
            };
            emit_create(tx, record::automation_run_value(&from_before)).expect("handed across rounds");

            assert!(tx.take_blobs_let_go().is_empty(), "no round has gone yet");
            let (a3, b3) = a_round(tx, &p, &run);
            written(tx);

            assert_eq!(steps_left(tx, &run), vec![a2.id, b2.id, a3.id, b3.id]);
            assert_eq!(tx.take_blobs_let_go(), vec![blob.to_string()], "its blob is reclaimed once this commits");
            assert!(read::automation_run_values_of(tx.conn(), a1.id).expect("values").is_empty());
            assert!(read::automation_run_values_of(tx.conn(), b1.id).expect("values").is_empty());
            assert!(read::attachments_for_target(tx.conn(), AttachmentTarget::AutomationRunStep, b1.id)
                .expect("files")
                .is_empty());
            let seqs: Vec<i64> =
                read::automation_run_tasks_of(tx.conn(), run.id).expect("rounds").iter().map(|r| r.seq).collect();
            assert_eq!(seqs, vec![1, 2, 3], "every round row stays");
            assert_eq!(read::automation_run_pass_ids(tx.conn(), run.id).expect("passes"), vec![pass.id]);
            assert_eq!(read::automation_run_values_of(tx.conn(), b2.id).expect("values").len(), 1);
            let kept = read::automation_run_values_of(tx.conn(), a2.id).expect("values");
            let kept = kept.iter().find(|v| v.id == from_before.id).expect("the value handed across stays");
            assert_eq!(kept.value.as_deref(), Some("Bob's note"));
            assert_eq!(kept.from_run_step_id, None, "where it came from is gone");
            {
                let mut check = tx.conn().prepare("PRAGMA foreign_key_check(automation_run_value)").expect("check the references");
                let broken = check.query_map([], |_| Ok(())).expect("check").count();
                assert_eq!(broken, 0, "no row is left naming one that went");
            }

            let (a4, b4) = a_round(tx, &p, &run);
            assert_eq!(steps_left(tx, &run), vec![a3.id, b3.id, a4.id, b4.id], "one round goes each time");
        });
    }

    /// **A run reads back whole after its first round's detail went** — the finished rounds from the run
    /// log, the round under way from the store, each step once, in the order they happened, with their
    /// reports, values and the steps they ran.
    #[test]
    fn a_run_reads_back_whole_from_the_run_log_and_the_store() {
        in_a_run_log("read-back", |tx| {
            let p = picture(tx, false, true);
            let run = a_run(tx, &p.automation);
            let mut walked = Vec::new();
            for _ in 0..3 {
                let (a, b) = a_round(tx, &p, &run);
                written(tx);
                walked.extend([a.id, b.id]);
            }
            let a4 = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open the fourth")).run_step;
            reported(tx, &a4, "found", "Carol is still at it", "the last note");
            walked.push(a4.id);
            assert!(!steps_left(tx, &run).contains(&walked[0]), "the first round's detail went from the store");

            let runs = tx.run_logs().map(|place| place.runs.clone());
            let detail = crate::run_log::detail(tx.conn(), runs.as_deref(), run.id).expect("read").expect("the run");

            let ids: Vec<i64> = detail.steps.iter().map(|s| s.step.id).collect();
            assert_eq!(ids, walked, "every step once, in the order they happened");
            let first = &detail.steps[0];
            assert_eq!(first.step.report, "Alice looked", "a report the store let go is read from the run log");
            assert_eq!(first.values[0].value.as_deref(), Some("the note"));
            let last = detail.steps.iter().find(|s| s.step.id == a4.id).expect("the round under way");
            assert_eq!(last.step.report, "Carol is still at it", "the round under way is read from the store");
            assert_eq!(last.values[0].value.as_deref(), Some("the last note"));
            assert_eq!(detail.rounds.iter().map(|r| r.seq).collect::<Vec<_>>(), vec![1, 2, 3, 4]);
            for s in &detail.steps {
                assert!(detail.defs.iter().any(|d| d.key() == s.step.def_key()), "each step it ran is there");
            }

            let store_alone = crate::run_log::detail(tx.conn(), None, run.id).expect("read").expect("the run");
            assert!(!store_alone.steps.iter().any(|s| s.step.id == walked[0]), "with no run log, the store alone");
            assert!(crate::run_log::detail(tx.conn(), runs.as_deref(), run.id + 1000).expect("read").is_none());
        });
    }

    /// **A round the run log does not hold stays** — on an engine with no run log, and where its file
    /// is not there.
    #[test]
    fn a_round_the_run_log_does_not_hold_stays() {
        fn three_rounds(tx: &WriteTx<'_>) {
            let p = picture(tx, false, true);
            let run = a_run(tx, &p.automation);
            let (a1, _) = a_round(tx, &p, &run);
            a_round(tx, &p, &run);
            a_round(tx, &p, &run);
            assert!(steps_left(tx, &run).contains(&a1.id), "the first round's detail stays");
        }
        with_tx(three_rounds);
        crate::ops::test_support::with_tx_keeping_runs(three_rounds);
    }

    /// **A run points at the saved version it was launched on and copies nothing** (`AMB-D-1219`) — each
    /// step execution names the step of that version it ran, and the run reads the same steps after the
    /// automation is saved again.
    #[test]
    fn a_run_points_at_its_version_and_each_step_names_what_it_ran() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let run = a_run(tx, &p.automation);
            let saved = read::automation_version_latest(tx.conn(), p.automation.id).expect("read").expect("saved");
            assert_eq!(run.automation_version, Some(saved.version));

            let (a, _) = a_round(tx, &p, &run);
            assert_eq!(
                a.def_key(),
                RunDefKey {
                    automation_version: Some(saved.version),
                    placement_id: Some(p.first.id),
                    step_id: p.first_action.entry_step_id,
                },
            );
            let before = crate::ops::automation_run::current_defs(tx.conn(), run.id).expect("defs");
            automation::placement_delete(tx, p.second.id).expect("the definition moves on");
            crate::ops::test_support::save_draft(tx, p.automation.id);
            let after = crate::ops::automation_run::current_defs(tx.conn(), run.id).expect("defs");
            assert_eq!(
                after.iter().map(|d| d.key()).collect::<Vec<_>>(),
                before.iter().map(|d| d.key()).collect::<Vec<_>>(),
                "a saved version is never written on",
            );
        });
    }

    /// Where a step's terminal is opened: the setting `work_dir_ref` names, and the input of that name
    /// where no setting carries it.
    ///
    /// **The value is JSON, and the folder is not.** A setting's answer is written `"/work/here"` —
    /// quotes and all — and a path handed to a terminal with its quotes still on it is a folder
    /// nothing can find.
    #[test]
    fn the_terminal_opens_in_the_folder_the_step_names() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            automation::cfg_add(
                tx,
                p.first_action.id,
                "作業フォルダ",
                crate::model::AutomationCfgKind::Folder,
                true,
                None,
            )
            .expect("setting");
            automation::cfg_set(tx, p.first.id, "作業フォルダ", Some("\"/work/here\"")).expect("answer");
            automation::step_update(
                tx,
                p.first_action.entry_step_id.expect("an entry step"),
                None,
                None,
                None,
                Some(Some("作業フォルダ")),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
            )
            .expect("point the step at it");
            let run = a_run(tx, &p.automation);
            let opening = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
            assert_eq!(opening.folder.as_deref(), Some("/work/here"));
        });
    }

    /// A step that names no folder, opened before the run has taken a task, opens where a pane of its
    /// project opens — which is somebody else's answer, and this one says nothing about it.
    #[test]
    fn a_step_that_names_no_folder_answers_none() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let run = a_run(tx, &p.automation);
            let opening = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
            assert_eq!(opening.folder, None);
        });
    }

    /// The project bound to two folders, a task filed in the second of them (or in neither), and the
    /// step after the one that took it, which names no folder.
    fn opened_on_a_task(tx: &WriteTx<'_>, at_second: bool) -> (Opening, String) {
        let p = picture(tx, false, false);
        let project = p.automation.project_id;
        let one = amenbo_scratch::scratch("step-folder-one");
        let two = amenbo_scratch::scratch("step-folder-two");
        let mut reg = crate::binding::Registry::default();
        for dir in [&one, &two] {
            reg.project_dirs.entry(project).or_default().insert(dir.to_string_lossy().into_owned());
        }
        crate::overview::write_bindings(tx, &reg).expect("bind");
        let second_dir = two.to_string_lossy().into_owned();
        let at = crate::overview::bound_folders(tx.conn())
            .expect("folders")
            .into_iter()
            .find(|f| f.dir == second_dir)
            .map(|f| f.id);
        let task = super::super::task::add(
            tx,
            super::super::task::NewTask {
                title: "直すもの".to_string(),
                project_id: Some(project),
                due: None,
                start: None,
                priority: None,
                notes: String::new(),
                created_by_kind: None,
                at_binding_id: at.filter(|_| at_second),
                made_in: None,
                role_id: None,
                made_in_run_step_id: None,
            },
        )
        .expect("add task")
        .id;
        super::super::task::finish_creating(tx, task, ActorKind::Ai).expect("finish creating the task");

        let run = a_run(tx, &p.automation);
        let first = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
        crate::ops::automation_report::take(tx, first.run_step.id, task).expect("take");
        reported(tx, &first.run_step, "found", "Found one thing.", "the note");
        (ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open")), second_dir)
    }

    /// **A step that names no folder opens in the working folder of the task its run is on**, not in
    /// whichever folder of the project comes first — the place the built-in that cuts a worktree reads.
    #[test]
    fn a_step_that_names_no_folder_opens_in_the_tasks_folder() {
        with_tx(|tx| {
            let (opening, second_dir) = opened_on_a_task(tx, true);
            assert_eq!(opening.folder, Some(second_dir));
        });
    }

    /// A task with no working folder leaves the step where a pane of its project opens.
    #[test]
    fn a_task_with_no_folder_answers_none() {
        with_tx(|tx| {
            let (opening, _) = opened_on_a_task(tx, false);
            assert_eq!(opening.folder, None);
        });
    }

    /// **A step is told the task its run is on, at the end of the preamble** (`AMB-T-5413`) — without a
    /// wire, so it knows its task wherever it is placed. The step that takes it is told none: its
    /// stretch has no task until it takes one.
    #[test]
    fn the_preamble_ends_on_the_task_once_one_is_taken() {
        with_tx(|tx| {
            let p = picture(tx, false, false);
            let run = a_run(tx, &p.automation);
            let first = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
            assert!(!first.text.contains("working on now"), "{}", first.text);

            let task = crate::ops::test_support::mk_task(tx, "直すもの");
            crate::ops::automation_report::take(tx, first.run_step.id, task).expect("take");
            reported(tx, &first.run_step, "found", "Found one thing.", "the note");

            let second = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
            let preamble = crate::agents::preamble("amenbo");
            let expected = format!("{preamble}\n\nThe task this run is working on now is AMB-T-{task}.\n\n");
            assert!(second.text.starts_with(&expected), "{}", second.text);
        });
    }

    #[test]
    fn the_text_carries_the_preamble_the_prompt_and_the_ways_out() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let run = a_run(tx, &p.automation);
            let opening = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
            let text = opening.text;

            assert!(text.starts_with("You are one step of an automation run"), "{text}");
            assert!(text.contains("## What to do\n\nlook at it"), "{text}");
            let note = crate::ops::test_support::out_port(tx, opening.run_step.id, None, "note");
            let task = crate::ops::test_support::out_port(tx, opening.run_step.id, None, "タスク");
            assert!(text.contains(&format!("\"found\" — `{note}` note (value)")), "{text}");
            assert!(
                text.contains(&format!("\"完了\" — `{task}` タスク (task_take, required)")),
                "{text}"
            );
            assert!(text.contains("the error way out — nothing to hand on"), "{text}");
            assert!(
                !text.contains("## What you have been handed"),
                "the first step is handed nothing: {text}"
            );
        });
    }

    #[test]
    fn only_a_step_nobody_watches_is_told_so() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let watched = p.second_action.entry_step_id.expect("an entry step");
            automation::step_update(tx, watched, None, None, Some(true), None, None, None, None, None, None, None, None, None)
                .expect("make the step interactive");
            let run = a_run(tx, &p.automation);

            let first = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
            assert!(first.text.contains(UNWATCHED), "{}", first.text);
            reported(tx, &first.run_step, "found", "Found one thing.", "the note");
            let second = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open")).text;
            assert!(!second.contains(UNWATCHED), "{second}");
        });
    }

    /// **What was answered where a step was placed reaches its agent** (`AMB-T-5410`). Before, only the
    /// setting `work_dir_ref` names was read, and a queue somebody chose on the build screen had to be
    /// written into the prompt by hand — so the same action placed twice could not take two queues.
    #[test]
    fn the_text_carries_the_settings_answered_where_the_step_was_placed() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let kind = crate::model::AutomationCfgKind::TaskFilter;
            automation::cfg_add(tx, p.first_action.id, "受信箱", kind, true, None).expect("filter");
            let kind = crate::model::AutomationCfgKind::Text;
            automation::cfg_add(tx, p.first_action.id, "観点", kind, true, None).expect("text");
            let kind = crate::model::AutomationCfgKind::Number;
            automation::cfg_add(tx, p.first_action.id, "上限", kind, false, None).expect("number");
            let filter = r#"{"assignee":["me-ai"],"status":["todo","blocked"]}"#;
            automation::cfg_set(tx, p.first.id, "受信箱", Some(filter)).expect("answer the filter");
            automation::cfg_set(tx, p.first.id, "観点", Some("\"速さ\"")).expect("answer the text");
            let run = a_run(tx, &p.automation);
            let text = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open")).text;

            let cli = crate::config::Paths::command_name();
            assert!(text.contains("## Your settings"), "{text}");
            assert!(
                text.contains(&format!(
                    "- 受信箱: the tasks `{cli} task list --filter \"assignee:me-ai status:todo,blocked\" --sort=priority --actor ai` lists, in that order"
                )),
                "{text}"
            );
            assert!(text.contains("- 観点: 速さ"), "the quotes are JSON's, not the answer's: {text}");
            assert!(text.contains("- 上限: not answered"), "{text}");
            let settings = text.find("## Your settings").expect("settings");
            let todo = text.find("## What to do").expect("what to do");
            assert!(settings < todo, "the settings come before the prompt that reads them: {text}");
        });
    }

    #[test]
    fn a_step_placed_with_no_settings_is_told_of_none() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let run = a_run(tx, &p.automation);
            let text = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open")).text;
            assert!(!text.contains("## Your settings"), "{text}");
        });
    }

    /// The expression is what `task list --filter` reads: one part's values any-of, the parts both —
    /// and a part written as one string is a list of one.
    #[test]
    fn a_task_filter_answer_reads_as_the_filter_expression() {
        assert_eq!(
            taskfilter_expr(r#"{"status":["todo","blocked"],"ready":["yes"]}"#).as_deref(),
            Some("ready:yes status:todo,blocked")
        );
        assert_eq!(taskfilter_expr(r#"{"status":"todo"}"#).as_deref(), Some("status:todo"));
        assert_eq!(taskfilter_expr(r#"{"status":[]}"#), None, "no part left");
        // `AMB-T-5551`: a `dim:` value may hold a comma, so joining two would read as one value.
        assert_eq!(
            taskfilter_expr(r#"{"dim":["テーマ=メイン","フェーズ=運用第2期"],"status":["todo"]}"#).as_deref(),
            Some("dim:テーマ=メイン dim:フェーズ=運用第2期 status:todo")
        );
        assert_eq!(taskfilter_expr(r#""todo""#), None, "not an object of parts");
        assert_eq!(taskfilter_expr("status:todo"), None, "not JSON");
    }

    /// **The order rides beside the parts, not among them** (`AMB-T-5411`): it says which task comes
    /// first, and a `sort:` in the filter expression would be refused as a key `--filter` does not have.
    /// An answer that names no order is taken highest priority first.
    #[test]
    fn a_task_filter_answer_keeps_its_order_apart_from_its_parts() {
        let answer = r#"{"status":["todo"],"sort":"-due"}"#;
        assert_eq!(taskfilter_expr(answer).as_deref(), Some("status:todo"));
        assert_eq!(taskfilter_sort(answer), "-due");
        assert_eq!(taskfilter_sort(r#"{"status":["todo"]}"#), "priority", "none named");
        assert_eq!(taskfilter_sort(r#"{"status":["todo"],"sort":""}"#), "priority", "an empty order is none");
        assert_eq!(taskfilter_expr(r#"{"sort":"due"}"#), None, "an order alone narrows nothing");
    }

    /// The order an answer names is the one the step is handed, spelled after the filter.
    #[test]
    fn the_settings_line_spells_the_order_the_answer_names() {
        let cfg = RunDefCfg {
            name: "受信箱".to_string(),
            kind: crate::model::AutomationCfgKind::TaskFilter,
            required: true,
            options: None,
            value: Some(r#"{"status":["todo"],"sort":"-created"}"#.to_string()),
        };
        let cli = crate::config::Paths::command_name();
        assert_eq!(
            one_setting(&cfg),
            format!("受信箱: the tasks `{cli} task list --filter \"status:todo\" --sort=-created --actor ai` lists, in that order")
        );
    }

    /// **The preamble is Amenbo's, not the automation's** (`AMB-D-952`). No row carries it, so every
    /// run of every automation opens on the same sentences — and since nobody types them any more,
    /// they may name the commands a step reads its run back with (`AMB-T-5325`).
    #[test]
    fn every_step_opens_on_the_standing_sentences_and_is_told_how_to_read_what_came_before() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let run = a_run(tx, &p.automation);
            let text = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open")).text;

            assert!(text.starts_with(&crate::agents::preamble("amenbo")), "{text}");
            assert!(text.contains("`amenbo automation run-show <run>`"), "{text}");
            assert!(text.contains("`amenbo attach show`"), "{text}");
        });
    }

    /// **The text names the command each kind is actually handed on with** (`AMB-T-5279`).
    ///
    /// A step's agent does what the text says. It said "put each one down with `automation step-out`" for
    /// every kind, and the one kind every automation has to start with — the task the run is about —
    /// cannot be put down that way at all: a built-in takes it (`AMB-D-964`), so a step following the
    /// text was refused every time. The text says so, and names no command for it.
    #[test]
    fn the_text_names_a_command_per_kind_and_none_for_the_task_the_run_works() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            mk_out(tx, &p.first_action, Some("found"), "raised", AutomationPortKind::TaskMake, false);
            let run = a_run(tx, &p.automation);
            let text = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open")).text;

            assert!(text.contains("- a value — `amenbo automation step-out <id>=<value> --actor ai`"), "{text}");
            assert!(
                text.contains("the task the run works — not yours to put down: a built-in takes it"),
                "{text}"
            );
            assert!(!text.contains("step-take"), "{text}");
            assert!(text.contains("`amenbo automation step-done --exit <id> --report - --actor ai`"), "{text}");
            assert!(
                text.contains("a task you raised along the way — `amenbo automation step-out <id>=<task> --actor ai`"),
                "{text}"
            );
            // The line that was wrong: one command for every kind.
            assert!(!text.contains("Put each one down with `amenbo automation step-out"), "{text}");
            // A kind this step declares nothing of is not explained at it.
            assert!(!text.contains("a file — `amenbo automation step-out"), "{text}");
        });
    }

    #[test]
    fn a_value_travels_along_the_wire_and_is_written_down_under_the_reading_step_s_name() {
        with_tx(|tx| {
            let p = picture(tx, true, true);
            let run = a_run(tx, &p.automation);
            let first = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
            reported(tx, &first.run_step, "found", "Found one thing.\nAnd more below.", "the note");

            let second = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
            assert_eq!(second.run_step.seq, 2);
            assert_eq!(
                second.run_step.run_task_id, first.run_step.run_task_id,
                "a step that takes no task joins the stretch under way",
            );
            let handed = read::automation_run_values_of(tx.conn(), second.run_step.id)
                .expect("values");
            assert_eq!(handed.len(), 1);
            assert_eq!(handed[0].direction, AutomationPortDirection::In);
            assert_eq!(handed[0].port_id, crate::ops::test_support::in_port(tx, &second.run_step, "note"));
            assert_eq!(handed[0].value.as_deref(), Some("the note"));
            assert_eq!(
                handed[0].from_run_step_id,
                Some(first.run_step.id),
                "the chain back to what produced it",
            );
            assert!(second.text.contains("- note: the note"), "{}", second.text);
        });
    }

    #[test]
    fn a_name_that_matches_without_a_wire_is_not_handed_over() {
        with_tx(|tx| {
            let p = picture(tx, false, false);
            let run = a_run(tx, &p.automation);
            let first = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
            reported(tx, &first.run_step, "found", "Found one thing.", "the note");

            let second = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
            assert!(
                read::automation_run_values_of(tx.conn(), second.run_step.id)
                    .expect("values")
                    .is_empty(),
                "the two ports share a name and nothing joins them",
            );
        });
    }

    #[test]
    fn the_newest_of_several_producers_is_the_one_handed_over() {
        with_tx(|tx| {
            let p = picture(tx, true, true);
            let run = a_run(tx, &p.automation);
            let def = def_of(tx, &run, &p.first);
            let once = ready(open(tx, run.id, def.key(), None).expect("open"));
            reported(tx, &once.run_step, "found", "First time.", "the first note");
            let twice = ready(open(tx, run.id, def.key(), None).expect("open again"));
            reported(tx, &twice.run_step, "found", "Second time.", "the second note");

            let second = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
            let handed =
                read::automation_run_values_of(tx.conn(), second.run_step.id).expect("values");
            assert_eq!(handed[0].value.as_deref(), Some("the second note"));
        });
    }

    /// **A value travels along the wires the run launched with** (`AMB-D-961`). The saved versions hold
    /// them — the automation's, and those of the two actions its placements stand on — so a picture that
    /// has since lost every wire, written straight to the table here, still hands the note on. An action
    /// nobody has saved is read as it stands, so both are saved before the launch.
    #[test]
    fn a_value_travels_along_the_wire_the_run_launched_with_after_the_picture_loses_it() {
        with_tx(|tx| {
            let p = picture(tx, true, true);
            for (action, placement) in [(&p.first_action, &p.first), (&p.second_action, &p.second)] {
                let saved = automation::action_save(tx, action.id).expect("save the action");
                automation::placement_version_set(tx, placement.id, saved.version).expect("stand on that version");
            }
            let run = a_run(tx, &p.automation);
            tx.conn().execute("DELETE FROM automation_wire", []).expect("the picture moves on");

            let first = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
            reported(tx, &first.run_step, "found", "Found one thing.", "the note");
            let second = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
            let handed =
                read::automation_run_values_of(tx.conn(), second.run_step.id).expect("values");
            assert_eq!(handed.len(), 1);
            assert_eq!(handed[0].value.as_deref(), Some("the note"));
        });
    }

    /// **A value travels after the step that produced it is deleted** (`AMB-D-1015`). The definition can
    /// be rewritten while a run goes, and the saved version of the action the placement stands on still
    /// names the step, which is what the wire it launched with is matched by.
    #[test]
    fn a_value_travels_along_the_wire_after_the_producing_step_is_deleted() {
        with_tx(|tx| {
            let p = picture(tx, true, true);
            let saved = automation::action_save(tx, p.first_action.id).expect("save the action");
            automation::placement_version_set(tx, p.first.id, saved.version).expect("stand on that version");
            let run = a_run(tx, &p.automation);
            let def = def_of(tx, &run, &p.first);
            let first = ready(open(tx, run.id, def.key(), None).expect("open"));
            reported(tx, &first.run_step, "found", "Found one thing.", "the note");
            let step = def.step_id.expect("the version names its step");
            automation::step_delete(tx, step).expect("the definition moves on");

            assert_eq!(def_of(tx, &run, &p.first).step_id, Some(step), "the version keeps the id");
            let second = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
            let handed =
                read::automation_run_values_of(tx.conn(), second.run_step.id).expect("values");
            assert_eq!(handed.len(), 1);
            assert_eq!(handed[0].value.as_deref(), Some("the note"));
        });
    }

    /// **A value travels after the placement that produced it is taken off** (`AMB-D-1015`), for the
    /// reason the step's deletion above gives.
    #[test]
    fn a_value_travels_along_the_wire_after_the_producing_placement_is_taken_off() {
        with_tx(|tx| {
            let p = picture(tx, true, true);
            let run = a_run(tx, &p.automation);
            let def = def_of(tx, &run, &p.first);
            let first = ready(open(tx, run.id, def.key(), None).expect("open"));
            reported(tx, &first.run_step, "found", "Found one thing.", "the note");
            crate::ops::test_support::start_at(tx, p.automation.id, p.second.id);
            automation::placement_delete(tx, p.first.id).expect("the definition moves on");

            let kept = crate::ops::automation_run::def_at(tx.conn(), run.id, def.key()).expect("read").expect("the step");
            assert_eq!(kept.placement_id, Some(p.first.id), "the version keeps the id");
            let second = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
            let handed =
                read::automation_run_values_of(tx.conn(), second.run_step.id).expect("values");
            assert_eq!(handed.len(), 1);
            assert_eq!(handed[0].value.as_deref(), Some("the note"));
        });
    }

    #[test]
    fn a_required_input_with_nothing_in_it_stops_the_run_without_opening_anything() {
        with_tx(|tx| {
            let p = picture(tx, true, true);
            let run = a_run(tx, &p.automation);
            let before = read::automation_run_steps_of(tx.conn(), run.id).expect("read").len();

            match open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open") {
                Opened::Ready(_) => panic!("nothing has produced the note"),
                Opened::Stopped { run: stopped, missing, .. } => {
                    assert_eq!(missing, vec!["note".to_string()]);
                    assert_eq!(stopped.status, AutomationRunStatus::Failed);
                    assert!(stopped.ended_at.is_some());
                    assert_eq!(
                        stopped.stopped_reason,
                        Some(AutomationStoppedReason::NoInput),
                        "the record says what happened",
                    );
                }
                Opened::NoAgent { agent, .. } => panic!("cannot start {agent}"),
                Opened::Carried { .. } | Opened::Waiting { .. } | Opened::LeftToWait { .. } | Opened::LetGo { .. } | Opened::Holding { .. } => panic!("not a built-in"),
                Opened::LeftTaskOpen { .. } => panic!("left a task open"),
                Opened::Script(_) => panic!("not a script"),
                Opened::WaitsForRoom { .. } => panic!("not kept out of an action"),
            }
            assert_eq!(
                read::automation_run_steps_of(tx.conn(), run.id).expect("read").len(),
                before,
                "no half-opened execution is left behind",
            );
        });
    }

    /// **The agent went away while the run was out**, which the launch check cannot have caught: it
    /// asked once, at the press, and this run has been standing since. What this holds is that the
    /// run is ended rather than left `running` on a step nothing can open — with the reason that says
    /// which ending it was, so the row on the running tab reads apart from a stop by hand.
    #[test]
    fn a_step_whose_agent_this_machine_cannot_start_any_more_stops_the_run() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let run = a_run(tx, &p.automation);
            let before = read::automation_run_steps_of(tx.conn(), run.id).expect("read").len();

            // Everything this machine can start, and "claude" — what both steps ask for — is not in it.
            let here = ["codex".to_string()];
            match open(tx, run.id, def_of(tx, &run, &p.first).key(), Some(&here)).expect("open") {
                Opened::Ready(_) => panic!("nothing here can start claude"),
                Opened::Carried { .. } | Opened::Waiting { .. } | Opened::LeftToWait { .. } | Opened::LetGo { .. } | Opened::Holding { .. } => panic!("not a built-in"),
                Opened::LeftTaskOpen { .. } => panic!("left a task open"),
                Opened::Script(_) => panic!("not a script"),
                Opened::WaitsForRoom { .. } => panic!("not kept out of an action"),
                Opened::Stopped { missing, .. } => panic!("stopped for {missing:?}"),
                Opened::NoAgent { run: stopped, agent } => {
                    assert_eq!(agent, "claude");
                    assert_eq!(stopped.status, AutomationRunStatus::Failed);
                    assert!(stopped.ended_at.is_some());
                    assert_eq!(
                        stopped.stopped_reason,
                        Some(AutomationStoppedReason::NoAgent),
                    );
                }
            }
            assert_eq!(
                read::automation_run_steps_of(tx.conn(), run.id).expect("read").len(),
                before,
                "no half-opened execution is left behind",
            );
        });
    }

    /// **Nobody asked, so no step is judged on its agent** (`AMB-D-792`). A machine that has never
    /// probed has no list, and reading its silence as "nothing is installed" would stop every run on
    /// it.
    #[test]
    fn a_machine_that_was_never_asked_judges_no_step_on_its_agent() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let run = a_run(tx, &p.automation);

            let opening = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
            assert_eq!(opening.run_def.agent, "claude");
        });
    }

    #[test]
    fn an_input_nobody_needs_is_simply_absent() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let run = a_run(tx, &p.automation);
            let opening = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
            assert!(!opening.text.contains("## What you have been handed"), "{}", opening.text);
        });
    }

    #[test]
    fn the_story_is_one_line_a_step_and_stops_at_the_first_line_of_a_report() {
        with_tx(|tx| {
            let p = picture(tx, true, true);
            let run = a_run(tx, &p.automation);
            let first = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
            reported(tx, &first.run_step, "found", "Found one thing.\nAnd more below.", "the note");

            let second = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
            assert!(
                second.text.contains("1. 調べる — left through \"found\": Found one thing."),
                "{}",
                second.text,
            );
            assert!(!second.text.contains("And more below"), "{}", second.text);
        });
    }

    #[test]
    fn a_step_told_to_go_without_the_story_is_not_given_it() {
        with_tx(|tx| {
            let p = picture(tx, true, true);
            automation::step_update(tx, p.second.id, None, None, None, None, None, Some(false), None, None, None, None, None, None)
            .expect("history off");
            let run = a_run(tx, &p.automation);
            let first = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
            reported(tx, &first.run_step, "found", "Found one thing.", "the note");

            let second = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
            assert!(!second.text.contains("## What has happened so far"), "{}", second.text);
            assert!(second.text.contains("- note: the note"), "the values still go: {}", second.text);
        });
    }

    /// A task with notes, one decision linked to it, one comment and one file attached (`AMB-ATT-<n>`, the
    /// fourth value), taken by the first step of `p`.
    fn a_task_with_its_context(tx: &WriteTx<'_>, p: &Picture) -> (i64, i64, i64, i64) {
        let project = p.automation.project_id;
        let task = crate::ops::test_support::mk_task_in(tx, "直すもの", Some(project));
        crate::ops::task::update(
            tx,
            task,
            crate::ops::task::TaskPatch { notes: Some("## やること\n壊れた所を直す".into()), ..Default::default() },
        )
        .expect("notes");
        let decision = crate::ops::test_support::mk_decision_in(tx, "直し方を決めた", project);
        crate::ops::decision::update(
            tx,
            decision,
            crate::ops::decision::DecisionPatch { body: Some("こう直す".into()), ..Default::default() },
        )
        .expect("body");
        crate::ops::decision::finish_writing(tx, decision, None, crate::model::ActorKind::Ai).expect("settled");
        crate::ops::decision::link(tx, decision, task).expect("link");
        let comment = crate::ops::comment::add_comment(tx, task, ActorKind::Human, "ここも見て").expect("comment");
        let file = crate::ops::attachment::add_blob(
            tx,
            AttachmentTarget::Task,
            task,
            &"a".repeat(64),
            "明細.csv",
            Some("text/csv"),
            42,
            ActorKind::Human,
        )
        .expect("attach");
        (task, decision, comment.id, file.id)
    }

    /// **A step is handed the task its run is on, whole** (`AMB-D-965`) — its notes, the decision linked to
    /// it and its comment — so it does not go looking. The step that takes the task is handed none: it
    /// opens before there is one.
    #[test]
    fn a_step_is_handed_the_task_with_its_decisions_and_comments() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let (task, decision, comment, file) = a_task_with_its_context(tx, &p);
            let run = a_run(tx, &p.automation);
            let first = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
            assert!(!first.text.contains("## The task this run is on"), "{}", first.text);

            crate::ops::automation_report::take(tx, first.run_step.id, task).expect("take");
            reported(tx, &first.run_step, "found", "Found one thing.", "the note");

            let second = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
            let text = second.text;
            assert!(text.contains(&format!("## The task this run is on\n\n**AMB-T-{task}** — 直すもの")), "{text}");
            assert!(text.contains("### Its notes\n\n## やること\n壊れた所を直す"), "{text}");
            assert!(
                text.contains(&format!("### The decisions linked to it\n\n**AMB-D-{decision}** — 直し方を決めた (decided)")),
                "{text}"
            );
            assert!(text.contains("こう直す"), "{text}");
            assert!(text.contains(&format!("### Its comments, oldest first\n\n**AMB-TC-{comment}** — human, ")), "{text}");
            assert!(text.contains("ここも見て"), "{text}");
            assert!(text.contains(&format!("### Its attachments\n\n- AMB-ATT-{file}  blob  明細.csv  text/csv  42B")), "{text}");
            // It comes before what the run has done, which is read against it.
            let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("{s} in {text}"));
            assert!(at("## The task this run is on") < at("## What has happened so far"), "{text}");
        });
    }

    #[test]
    fn a_step_told_to_go_without_the_task_is_not_given_it() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let second_step = crate::ops::test_support::only_step(tx, &p.second_action);
            automation::step_update(
                tx,
                second_step.id,
                None,
                None,
                None,
                None,
                None,
                None,
                Some(false),
                Some(false),
                Some(false),
                None,
                None,
                None,
            )
            .expect("task off");
            let (task, _, _, _) = a_task_with_its_context(tx, &p);
            let run = a_run(tx, &p.automation);
            let first = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
            crate::ops::automation_report::take(tx, first.run_step.id, task).expect("take");
            reported(tx, &first.run_step, "found", "Found one thing.", "the note");

            let second = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
            assert!(!second.text.contains("## The task this run is on"), "{}", second.text);
            assert!(second.text.contains("working on now is AMB-T-"), "the preamble still names it: {}", second.text);
        });
    }

    /// **Each part of the task is on a switch of its own**: a step that keeps the notes and lets the
    /// decisions and the comments go is handed the task's title and notes, and nothing of the other two.
    #[test]
    fn a_step_handed_the_notes_alone_is_given_neither_the_decisions_nor_the_comments() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let second_step = crate::ops::test_support::only_step(tx, &p.second_action);
            automation::step_update(
                tx,
                second_step.id,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                Some(false),
                Some(false),
                None,
                None,
                None,
            )
            .expect("decisions and comments off");
            let (task, _, _, _) = a_task_with_its_context(tx, &p);
            let run = a_run(tx, &p.automation);
            let first = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
            crate::ops::automation_report::take(tx, first.run_step.id, task).expect("take");
            reported(tx, &first.run_step, "found", "Found one thing.", "the note");

            let text = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open")).text;
            assert!(text.contains(&format!("## The task this run is on\n\n**AMB-T-{task}** — 直すもの")), "{text}");
            assert!(text.contains("### Its notes\n\n## やること\n壊れた所を直す"), "{text}");
            assert!(!text.contains("### The decisions linked to it"), "{text}");
            assert!(!text.contains("こう直す"), "{text}");
            assert!(!text.contains("### Its comments"), "{text}");
            assert!(!text.contains("ここも見て"), "{text}");
            // The files attached are not behind a switch: a step handed the task at all is told of them.
            assert!(text.contains("### Its attachments\n\n- AMB-ATT-"), "{text}");
        });
    }

    /// A task with no file attached is handed without an empty attachments heading.
    #[test]
    fn a_task_with_no_attachments_is_handed_without_the_heading() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let task = crate::ops::test_support::mk_task_in(tx, "添付の無いもの", Some(p.automation.project_id));
            let run = a_run(tx, &p.automation);
            let first = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
            crate::ops::automation_report::take(tx, first.run_step.id, task).expect("take");
            reported(tx, &first.run_step, "found", "Found one thing.", "the note");

            let text = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open")).text;
            assert!(text.contains(&format!("## The task this run is on\n\n**AMB-T-{task}** — 添付の無いもの")), "{text}");
            assert!(!text.contains("### Its attachments"), "{text}");
        });
    }

    /// Mark the action one spot stands on as taking one run at a time. The action is not saved, so the
    /// spot reads it as it stands, and so does every run.
    fn one_at_a_time(tx: &WriteTx<'_>, placement: &AutomationPlacement) {
        tx.conn()
            .execute("UPDATE automation_action SET one_at_a_time = 1 WHERE id = ?1", [placement.action_id])
            .expect("one run at a time");
    }

    fn kept_out(opened: Opened) -> (AutomationRun, i64) {
        match opened {
            Opened::WaitsForRoom { run, behind } => (run, behind),
            other => panic!("expected to be kept out, opened {other:?}"),
        }
    }

    /// A run that has done the first spot and stands before the second.
    fn at_the_second(tx: &WriteTx<'_>, p: &Picture) -> AutomationRun {
        let run = a_run(tx, &p.automation);
        let first = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open the first"));
        reported(tx, &first.run_step, "found", "見つけた", "the note");
        run
    }

    #[test]
    fn a_run_waits_outside_an_action_another_run_is_in_and_writes_nothing() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            crate::ops::test_support::room_for_runs(tx, p.automation.id);
            let alice = at_the_second(tx, &p);
            let bob = at_the_second(tx, &p);
            one_at_a_time(tx, &p.second);

            ready(open(tx, alice.id, def_of(tx, &alice, &p.second).key(), None).expect("alice goes in"));
            let steps_before = read::automation_run_steps_of(tx.conn(), bob.id).expect("steps").len();
            let (run, behind) = kept_out(open(tx, bob.id, def_of(tx, &bob, &p.second).key(), None).expect("open"));

            assert_eq!(behind, alice.id);
            assert_eq!(run.status, AutomationRunStatus::Running, "waiting is not a state of its own");
            assert_eq!(
                read::automation_run_steps_of(tx.conn(), bob.id).expect("steps").len(),
                steps_before,
                "nothing is written for a run kept out",
            );
            assert_eq!(
                super::super::automation_run::waits_for_room(tx.conn(), bob.id).expect("read"),
                Some(super::super::automation_run::ForRoom { action_id: p.second_action.id, behind: alice.id }),
            );
            assert_eq!(super::super::automation_run::waits_for_room(tx.conn(), alice.id).expect("read"), None);
        });
    }

    #[test]
    fn an_action_that_takes_any_number_of_runs_keeps_nobody_out() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            crate::ops::test_support::room_for_runs(tx, p.automation.id);
            let alice = at_the_second(tx, &p);
            let bob = at_the_second(tx, &p);

            ready(open(tx, alice.id, def_of(tx, &alice, &p.second).key(), None).expect("alice goes in"));
            ready(open(tx, bob.id, def_of(tx, &bob, &p.second).key(), None).expect("bob goes in beside her"));
        });
    }

    #[test]
    fn the_action_is_free_once_the_run_inside_leaves_it_by_its_way_out() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            crate::ops::test_support::room_for_runs(tx, p.automation.id);
            let alice = a_run(tx, &p.automation);
            let bob = a_run(tx, &p.automation);
            one_at_a_time(tx, &p.first);

            let inside = ready(open(tx, alice.id, def_of(tx, &alice, &p.first).key(), None).expect("alice goes in"));
            let (_, behind) = kept_out(open(tx, bob.id, def_of(tx, &bob, &p.first).key(), None).expect("open"));
            assert_eq!(behind, alice.id);

            reported(tx, &inside.run_step, "found", "見つけた", "the note");
            ready(open(tx, bob.id, def_of(tx, &bob, &p.first).key(), None).expect("bob goes in now"));
        });
    }

    #[test]
    fn the_action_is_free_once_the_run_inside_ends() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            crate::ops::test_support::room_for_runs(tx, p.automation.id);
            let alice = at_the_second(tx, &p);
            let bob = at_the_second(tx, &p);
            one_at_a_time(tx, &p.second);

            ready(open(tx, alice.id, def_of(tx, &alice, &p.second).key(), None).expect("alice goes in"));
            kept_out(open(tx, bob.id, def_of(tx, &bob, &p.second).key(), None).expect("open"));
            super::super::automation_stop::stop(tx, alice.id, super::super::automation_stop::Ending::Canceled)
                .expect("force-cancel alice");

            ready(open(tx, bob.id, def_of(tx, &bob, &p.second).key(), None).expect("bob goes in now"));
        });
    }

    #[test]
    fn runs_kept_out_go_in_in_the_order_they_came() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            crate::ops::test_support::room_for_runs(tx, p.automation.id);
            let alice = at_the_second(tx, &p);
            let bob = at_the_second(tx, &p);
            let carol = at_the_second(tx, &p);
            one_at_a_time(tx, &p.second);

            ready(open(tx, alice.id, def_of(tx, &alice, &p.second).key(), None).expect("alice goes in"));
            kept_out(open(tx, bob.id, def_of(tx, &bob, &p.second).key(), None).expect("open"));
            kept_out(open(tx, carol.id, def_of(tx, &carol, &p.second).key(), None).expect("open"));
            super::super::automation_stop::stop(tx, alice.id, super::super::automation_stop::Ending::Canceled)
                .expect("force-cancel alice");

            let (_, behind) = kept_out(open(tx, carol.id, def_of(tx, &carol, &p.second).key(), None).expect("open"));
            assert_eq!(behind, bob.id, "bob came first, so carol waits behind him with nobody inside");
            ready(open(tx, bob.id, def_of(tx, &bob, &p.second).key(), None).expect("bob goes in"));
            let (_, behind) = kept_out(open(tx, carol.id, def_of(tx, &carol, &p.second).key(), None).expect("open"));
            assert_eq!(behind, bob.id, "and then behind him inside");
        });
    }

    #[test]
    fn a_run_kept_out_pauses_at_once_and_comes_back_to_its_place() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            crate::ops::test_support::room_for_runs(tx, p.automation.id);
            let alice = at_the_second(tx, &p);
            let bob = at_the_second(tx, &p);
            let carol = at_the_second(tx, &p);
            one_at_a_time(tx, &p.second);

            ready(open(tx, alice.id, def_of(tx, &alice, &p.second).key(), None).expect("alice goes in"));
            let paused = match super::super::automation_stop::pause(tx, bob.id).expect("pause bob") {
                super::super::automation_stop::Paused::Now(ended) => ended.run,
                other => panic!("expected bob to pause at once, got {other:?}"),
            };
            assert_eq!(paused.status, AutomationRunStatus::Paused);
            assert_eq!(paused.pause_kind, Some(AutomationPauseKind::EndOfAction));

            super::super::automation_stop::stop(tx, alice.id, super::super::automation_stop::Ending::Canceled)
                .expect("force-cancel alice");
            ready(open(tx, carol.id, def_of(tx, &carol, &p.second).key(), None).expect("a paused run is out of the line"));

            // A latecomer comes to the action before bob is picked up again.
            let latecomer = at_the_second(tx, &p);
            one_at_a_time(tx, &p.second);
            super::super::automation_stop::resume(tx, bob.id, None, super::super::automation_run::nothing_asked(), None)
                .expect("resume bob");
            let (_, behind) = kept_out(open(tx, bob.id, def_of(tx, &bob, &p.second).key(), None).expect("open"));
            assert_eq!(behind, carol.id, "carol is inside now");
            super::super::automation_stop::stop(tx, carol.id, super::super::automation_stop::Ending::Canceled)
                .expect("force-cancel carol");
            let (_, behind) = kept_out(open(tx, latecomer.id, def_of(tx, &latecomer, &p.second).key(), None).expect("open"));
            assert_eq!(behind, bob.id, "bob came to it before the latecomer, and keeps that place");
        });
    }

    #[test]
    fn a_run_asked_to_pause_while_kept_out_is_paused_on_its_next_look() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            crate::ops::test_support::room_for_runs(tx, p.automation.id);
            let alice = at_the_second(tx, &p);
            let bob = at_the_second(tx, &p);
            one_at_a_time(tx, &p.second);
            ready(open(tx, alice.id, def_of(tx, &alice, &p.second).key(), None).expect("alice goes in"));
            tx.conn()
                .execute("UPDATE automation_run SET pause_requested = 1 WHERE id = ?1", [bob.id])
                .expect("asked before it was kept out");

            let (run, _) = kept_out(open(tx, bob.id, def_of(tx, &bob, &p.second).key(), None).expect("open"));
            assert_eq!(run.status, AutomationRunStatus::Paused);
            assert_eq!(run.pause_kind, Some(AutomationPauseKind::EndOfAction));
        });
    }

    #[test]
    fn only_a_running_run_opens_a_step() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let run = a_run(tx, &p.automation);
            let def = def_of(tx, &run, &p.first).key();
            let stopped = stop(tx, run.clone()).expect("stop");
            let refused = open(tx, stopped.run.id, def, None).expect_err("a failed run opens nothing");
            assert!(refused.to_string().contains("failed"), "{refused}");
        });
    }

    // ───────────────────────── a script step ─────────────────────────

    /// **The picture with its second spot a script** (`AMB-D-1016`): it leaves by the done way out,
    /// optionally handing on a file `log`, or by "red", which requires a value `count` and calls a
    /// person. The program is the test binary itself, a file this machine runs on every OS, so the
    /// launch check lets it through; it is never started here.
    fn a_script_step(tx: &WriteTx<'_>) -> (Picture, AutomationRun) {
        let p = picture(tx, true, true);
        let step = crate::ops::test_support::only_step(tx, &p.second_action);
        let program = std::env::current_exe().expect("the test binary").to_string_lossy().into_owned();
        let script = automation::NewScript { program, args: Vec::new(), timeout_minutes: None };
        automation::step_update(tx, step.id, None, None, None, None, None, None, None, None, None, Some(Some(script)), None, None)
            .expect("make it a script");
        mk_exit(tx, &p.second_action, "red");
        mk_out(tx, &p.second_action, Some("red"), "count", AutomationPortKind::Value, true);
        mk_out(tx, &p.second_action, None, "log", AutomationPortKind::File, false);
        automation::edge_add(tx, AutomationPictureOwner::Automation, p.second.id, Some("red"), EdgeTarget::Halt, None)
            .expect("red calls a person");
        let task = crate::ops::test_support::mk_task_in(tx, "スクリプトで見る", Some(p.automation.project_id));
        let run = a_run(tx, &p.automation);
        let first = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
        crate::ops::automation_report::take(tx, first.run_step.id, task).expect("take");
        reported(tx, &first.run_step, "found", "Found one thing.", "the note");
        (p, run)
    }

    /// Open the script step of [`a_script_step`] on a machine that can start no agent at all: a script
    /// starts its program, so it is not judged on one.
    fn open_the_script(tx: &WriteTx<'_>, p: &Picture, run: &AutomationRun) -> ScriptOpening {
        let none: Vec<String> = Vec::new();
        match open(tx, run.id, def_of(tx, run, &p.second).key(), Some(&none)).expect("open") {
            Opened::Script(opening) => *opening,
            other => panic!("a script step opens no terminal, not {other:?}"),
        }
    }

    /// What a program came to, printing `out` and `err`.
    fn ran(ended: crate::ops::automation_script::Ended) -> crate::ops::automation_script::Ran {
        crate::ops::automation_script::Ran { ended, output_tail: "out\nerr\n".into() }
    }

    /// A program that ended with exit code 0 and wrote `output`.
    fn wrote(output: serde_json::Value) -> crate::ops::automation_script::Ran {
        ran(crate::ops::automation_script::Ended::Wrote { output, files: Vec::new() })
    }

    /// The outputs a step execution put down, by their port's name.
    fn put_down(tx: &WriteTx<'_>, run_step: &AutomationRunStep) -> Vec<(String, AutomationRunValue)> {
        let def = crate::ops::automation_run::def_of(tx.conn(), run_step).expect("read").expect("def");
        read::automation_run_values_of(tx.conn(), run_step.id)
            .expect("values")
            .into_iter()
            .filter(|v| v.direction == AutomationPortDirection::Out)
            .map(|v| (def.port_name(v.port_id).expect("a declared port"), v))
            .collect()
    }

    /// Make the role `run` sits in one started by a trigger, and write a pending start of it handed
    /// `title`, `notes` and `data`, as a trigger's firing keeps them (`AMB-D-1264`). The round the run
    /// starts takes it.
    fn pending_start_for(
        tx: &WriteTx<'_>,
        run: &AutomationRun,
        title: Option<&str>,
        notes: Option<&str>,
        data: Option<&str>,
    ) -> crate::model::AutomationPendingStart {
        let role = read::automation_role(tx.conn(), run.role_id.expect("a seat of a role"))
            .expect("read")
            .expect("the role");
        let by_trigger = crate::model::AutomationRole { starts_by: crate::model::RoleStart::Trigger, ..role.clone() };
        crate::ops::emit_update(tx, record::automation_role(&role), record::automation_role(&by_trigger))
            .expect("started by a trigger");
        let now = Timestamp::now();
        let pending = crate::model::AutomationPendingStart {
            id: read::next_id(tx.conn(), "automation_pending_start").expect("id"),
            automation_id: run.automation_id,
            role_id: role.id,
            role_name: role.name.clone(),
            trigger_id: None,
            trigger_name: "毎朝".into(),
            key: None,
            title: title.map(str::to_string),
            notes: notes.map(str::to_string),
            data: data.map(str::to_string),
            run_id: None,
            incident_task_id: None,
            created_at: now,
            updated_at: now,
        };
        emit_create(tx, record::automation_pending_start(&pending)).expect("a pending start");
        pending
    }

    /// [`pending_start_for`] a trigger that handed on a title, notes, data and one file; answers the
    /// file.
    fn handed_by_a_trigger(tx: &WriteTx<'_>, run: &AutomationRun) -> crate::model::Attachment {
        let pending =
            pending_start_for(tx, run, Some("issue #123"), Some("落ちるテストを直す"), Some(r#"{"issue":123}"#));
        crate::ops::attachment::add_blob(
            tx,
            AttachmentTarget::AutomationPendingStart,
            pending.id,
            &"f".repeat(64),
            "issue.md",
            Some("text/markdown"),
            12,
            ActorKind::Ai,
        )
        .expect("hand it a file")
    }

    /// **The step a round starts at is told what the trigger handed on** (`AMB-D-1133`, `AMB-D-1264`) —
    /// title, notes, data and files, read from the pending start the round took — and the step after it
    /// is not: that one is handed what travels on a wire.
    #[test]
    fn the_step_the_run_starts_at_is_told_what_the_trigger_handed_on_and_the_next_is_not() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let run = a_run(tx, &p.automation);
            let file = handed_by_a_trigger(tx, &run);

            let first = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
            let expected = format!(
                "## What the trigger that started this run handed on\n\n\
                 ### Title\n\nissue #123\n\n\
                 ### Notes\n\n落ちるテストを直す\n\n\
                 ### Data\n\n```json\n{{\n  \"issue\": 123\n}}\n```\n\n\
                 ### Files\n\n- AMB-ATT-{}  blob  issue.md  text/markdown  12B",
                file.id
            );
            assert!(first.text.contains(&expected), "{}", first.text);

            let task = crate::ops::test_support::mk_task(tx, "直すもの");
            crate::ops::automation_report::take(tx, first.run_step.id, task).expect("take");
            reported(tx, &first.run_step, "found", "Found one thing.", "the note");
            let second = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
            assert!(!second.text.contains(START_HEADING), "{}", second.text);
        });
    }

    /// A run of a role started by a task, and a round whose pending start was handed nothing, tell the
    /// step they start at nothing of it.
    #[test]
    fn a_run_handed_nothing_by_a_trigger_says_nothing_of_it() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let run = a_run(tx, &p.automation);
            let first = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
            assert!(!first.text.contains(START_HEADING), "{}", first.text);
        });
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let run = a_run(tx, &p.automation);
            pending_start_for(tx, &run, None, None, None);
            let first = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
            assert!(!first.text.contains(START_HEADING), "{}", first.text);
        });
    }

    /// **A round of a role started by a trigger takes the pending start that has waited longest**
    /// (`AMB-D-1259`), and holds it while it is under way; **with none to take, the run ends where its
    /// round starts** ([`Opened::LeftToWait`]), as one that finds no task does.
    #[test]
    fn a_round_of_a_role_started_by_a_trigger_takes_its_pending_start_or_ends_with_none() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let run = a_run(tx, &p.automation);
            let first = pending_start_for(tx, &run, Some("first"), None, None);
            let second = pending_start_for(tx, &run, Some("second"), None, None);
            ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
            let held = read::automation_pending_starts_taken_by(tx.conn(), run.id).expect("read");
            assert_eq!(held.iter().map(|h| h.id).collect::<Vec<_>>(), vec![first.id], "the one waiting longest");
            let waiting = crate::ops::automation_run::takeable_starts(tx.conn(), second.role_id).expect("read");
            assert_eq!(waiting.iter().map(|w| w.id).collect::<Vec<_>>(), vec![second.id], "the other waits");
        });
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let run = a_run(tx, &p.automation);
            let pending = pending_start_for(tx, &run, None, None, None);
            crate::ops::automation::pending_start_delete(tx, pending.id).expect("none left");
            match open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open") {
                Opened::LeftToWait { run } => assert_eq!(run.status, AutomationRunStatus::Completed),
                other => panic!("no pending start to take ends the run, not {other:?}"),
            }
        });
    }

    /// **A script the run starts at is handed what the trigger handed on**, for its `input.json`'s
    /// `start` (`AMB-D-1133`).
    #[test]
    fn a_script_the_run_starts_at_is_handed_what_the_trigger_handed_on() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let step = crate::ops::test_support::only_step(tx, &p.first_action);
            let program = std::env::current_exe().expect("the test binary").to_string_lossy().into_owned();
            let script = automation::NewScript { program, args: Vec::new(), timeout_minutes: None };
            automation::step_update(tx, step.id, None, None, None, None, None, None, None, None, None, Some(Some(script)), None, None)
                .expect("make it a script");
            let run = a_run(tx, &p.automation);
            let file = handed_by_a_trigger(tx, &run);
            let none: Vec<String> = Vec::new();
            let opening = match open(tx, run.id, def_of(tx, &run, &p.first).key(), Some(&none)).expect("open") {
                Opened::Script(opening) => *opening,
                other => panic!("a script step opens no terminal, not {other:?}"),
            };
            let start = opening.start.expect("handed what the trigger handed on");
            assert_eq!(start.title.as_deref(), Some("issue #123"));
            assert_eq!(start.notes.as_deref(), Some("落ちるテストを直す"));
            assert_eq!(start.data.as_deref(), Some(r#"{"issue":123}"#));
            assert_eq!(start.files.iter().map(|f| f.id).collect::<Vec<_>>(), vec![file.id]);
        });
    }

    /// **A script step is opened without a terminal and handed what its wires carry** — and is not
    /// judged on an agent, which it names none of.
    #[test]
    fn a_script_step_opens_without_a_terminal_and_is_handed_its_inputs() {
        with_tx(|tx| {
            let (p, run) = a_script_step(tx);
            let opening = open_the_script(tx, &p, &run);
            assert_eq!(opening.run_step.status, AutomationRunStepStatus::Running);
            assert_eq!(opening.ins, vec![("note".to_string(), ScriptIn::Text("the note".to_string()))]);
            assert!(opening.start.is_none(), "a step the run does not start at is handed no start");
            assert_eq!(opening.script.program, std::env::current_exe().expect("exe").to_string_lossy());
            let given = opening.given(&crate::blob::BlobStore::at(std::env::temp_dir())).expect("given");
            assert_eq!(given, vec![("note".to_string(), Given::Text("the note".to_string()))]);
        });
    }

    /// **The way out `output.json` names is the one the step leaves by**, with the outputs listed under
    /// it, its report, and the end of what the program printed.
    #[test]
    fn a_script_leaves_by_the_way_out_its_output_names() {
        with_tx(|tx| {
            let (p, run) = a_script_step(tx);
            let opening = open_the_script(tx, &p, &run);
            let output = serde_json::json!({
                "version": 1, "exit": "red", "outs": {"count": "3", "unknown": "x"}, "report": "3 failed",
            });
            let next = crate::ops::automation_report::script_ran(tx, opening.run_step.id, &wrote(output), &[])
                .expect("recorded");
            assert!(matches!(next, crate::ops::automation_report::Next::Halted(_)), "{next:?}");
            let ended = read::automation_run_step(tx.conn(), opening.run_step.id).expect("read").expect("row");
            assert_eq!(ended.status, AutomationRunStepStatus::Done);
            assert_eq!(ended.exit_id, crate::ops::test_support::way_out(tx, ended.id, "red"));
            assert_eq!(ended.report, "3 failed");
            assert_eq!(ended.output_tail, "out\nerr\n");
            let values = put_down(tx, &ended);
            assert_eq!(values.len(), 1, "an output the way out does not declare is not read");
            assert_eq!(values[0].0, "count");
            assert_eq!(values[0].1.value.as_deref(), Some("3"));
            assert_eq!(values[0].1.exit_id, ended.exit_id);
        });
    }

    /// **A file the program left is attached to the step and handed on**, and a report left out is said
    /// for it.
    #[test]
    fn a_file_a_script_left_is_attached_and_handed_on() {
        with_tx(|tx| {
            let (p, run) = a_script_step(tx);
            let opening = open_the_script(tx, &p, &run);
            let blob = crate::blob::BlobRef { hash: "b".repeat(64), size_bytes: 5 };
            let output = serde_json::json!({"version": 1, "exit": crate::model::DONE_EXIT, "outs": {"log": "log.txt"}});
            let next = crate::ops::automation_report::script_ran(
                tx,
                opening.run_step.id,
                &wrote(output),
                &[("log.txt".to_string(), blob)],
            )
            .expect("recorded");
            assert!(matches!(next, crate::ops::automation_report::Next::Closed(_)), "{next:?}");
            let ended = read::automation_run_step(tx.conn(), opening.run_step.id).expect("read").expect("row");
            assert_eq!(ended.exit_id, crate::ops::test_support::way_out(tx, ended.id, crate::model::DONE_EXIT));
            assert_eq!(ended.report, format!("The script left through \"{}\".", crate::model::DONE_EXIT));
            let values = put_down(tx, &ended);
            assert_eq!(values.len(), 1);
            assert_eq!(values[0].0, "log");
            let held = read::attachment(tx.conn(), values[0].1.attachment_id.expect("a file"))
                .expect("read")
                .expect("the attachment");
            assert_eq!(held.target_type, AttachmentTarget::AutomationRunStep);
            assert_eq!(held.target_id, ended.id);
            assert_eq!(held.filename.as_deref(), Some("log.txt"));
            assert_eq!(held.blob_hash, Some("b".repeat(64)));
            assert_eq!(held.size_bytes, Some(5));
        });
    }

    /// **A script step's result is recorded once the store is let go of** (`AMB-D-1237`). Another
    /// connection holds the write lock until the first try has answered `store_busy`, and a try after it
    /// records the result: the step does not stay `running`.
    ///
    /// Nothing here leans on time. The trying connection's `busy_timeout` is 0, so the first try is
    /// refused at once rather than waiting the lock out, and the holder lets go only once it has heard
    /// that refusal — however slow the machine, the first try meets the held lock and a later one does not.
    #[test]
    fn a_script_result_the_store_is_too_busy_for_is_recorded_on_a_later_try() {
        use crate::ops::automation_script::{retry_while_busy, RECORD_WAITS};
        use crate::store_engine::StoreEngine;
        let dir = amenbo_scratch::scratch("script-ran-busy");
        let path = dir.join("store.sqlite");
        let mut engine = StoreEngine::open(&path).expect("open the store");
        engine.keep_activity_in(dir.join("activity.jsonl"));
        engine.keep_run_logs_in(crate::run_log::Place { runs: dir.join("runs"), blobs: dir.join("blobs") });
        let run_step_id = {
            let tx = engine.write().expect("write transaction");
            let (p, run) = a_script_step(&tx);
            let id = open_the_script(&tx, &p, &run).run_step.id;
            tx.commit().expect("commit");
            id
        };

        let (taken, held) = std::sync::mpsc::channel();
        let (refused, heard) = std::sync::mpsc::channel();
        let holding = std::thread::spawn({
            let path = path.clone();
            move || {
                let holder = StoreEngine::open(&path).expect("open the store again");
                let lock = holder.write().expect("hold the write lock");
                taken.send(()).expect("say it is held");
                heard.recv().expect("the first try was refused");
                drop(lock);
            }
        });
        held.recv().expect("the lock is held");
        engine.conn().busy_timeout(std::time::Duration::ZERO).expect("refuse a held lock at once");

        let came = wrote(serde_json::json!({"version": 1, "exit": "red", "outs": {"count": "3"}}));
        let record = || -> crate::error::Result<()> {
            let tx = engine.write()?;
            crate::ops::automation_report::script_ran(&tx, run_step_id, &came, &[])?;
            tx.commit()?;
            Ok(())
        };
        let mut tries = 0;
        let mut refused = Some(refused);
        let recorded = retry_while_busy(
            &RECORD_WAITS,
            |e: &crate::error::Error| e.code() == "store_busy",
            || -> crate::error::Result<()> {
                tries += 1;
                let tried = record();
                if let Err(e) = &tried {
                    if e.code() == "store_busy" {
                        if let Some(refused) = refused.take() {
                            refused.send(()).expect("say the first try was refused");
                        }
                    }
                }
                tried
            },
        );
        // Should the first try not have been refused, the holder hears the sender go and fails, rather
        // than waiting for ever.
        drop(refused);
        holding.join().expect("the holder let go");
        recorded.expect("recorded once the lock was let go of");
        assert!(tries >= 2, "the first try ran into the held lock, so it was tried again: {tries}");

        let step = read::automation_run_step(engine.conn(), run_step_id).expect("read").expect("row");
        assert_eq!(step.status, AutomationRunStepStatus::Done, "the step does not stay running");
        assert_eq!(step.output_tail, "out\nerr\n");
        drop(engine);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **A failure other than a busy store is not tried again**, and a busy store is tried once for each
    /// wait and no more.
    #[test]
    fn only_a_busy_store_is_tried_again_and_only_as_many_times_as_there_are_waits() {
        use crate::ops::automation_script::retry_while_busy;
        let none = std::time::Duration::ZERO;
        let mut tries = 0;
        let refused: std::result::Result<(), &str> = retry_while_busy(&[none, none], |e: &&str| *e == "busy", || {
            tries += 1;
            Err("wrong")
        });
        assert_eq!((refused, tries), (Err("wrong"), 1));
        tries = 0;
        let busy: std::result::Result<(), &str> = retry_while_busy(&[none, none], |e: &&str| *e == "busy", || {
            tries += 1;
            Err("busy")
        });
        assert_eq!((busy, tries), (Err("busy"), 3));
    }

    /// An exit status that says the program ended with `code`.
    fn exit_code(code: i32) -> std::process::ExitStatus {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(code << 8)
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(code as u32)
        }
    }

    /// **Each of the six ways a script can fail leaves by the error way out** (`AMB-D-1016`) — not
    /// started, past its timeout, ended other than with 0, no `output.json` or one that does not read, a
    /// way out the step does not declare, a required output left out — with the reason in the report,
    /// the end of what it printed kept, and nothing it listed put down. What Amenbo fills on the error way
    /// out is put down instead (`AMB-D-1234`): the kind of failure and the reason, and no time.
    #[test]
    fn a_script_that_fails_any_of_six_ways_leaves_by_the_error_way_out() {
        use crate::ops::automation_script::Ended as Came;
        let cases = vec![
            ("not started", ran(Came::NotStarted("No such file".into())), "could not be started: No such file", "起動できない"),
            ("timed out", ran(Came::TimedOut), "still running after 30 minutes", "時間切れ"),
            ("failed", ran(Came::Failed(exit_code(4))), "exit code 4", "終了コード"),
            ("no output", ran(Came::NoOutput), "wrote no output.json", "出力が不正"),
            ("not json", ran(Came::NotJson("expected value".into())), "not JSON: expected value", "出力が不正"),
            (
                "no version",
                wrote(serde_json::json!({"exit": "red", "outs": {"count": "1"}})),
                "\"version\" is not 1",
                "出力が不正",
            ),
            (
                "undeclared",
                wrote(serde_json::json!({"version": 1, "exit": "blue", "outs": {"count": "1"}})),
                "names a way out \"blue\" the step does not declare",
                "出力が不正",
            ),
            (
                "required left out",
                wrote(serde_json::json!({"version": 1, "exit": "red", "outs": {"log": "x"}})),
                "leaves out what leaving through \"red\" requires: \"count\"",
                "出力が不正",
            ),
            ("stopped", ran(Came::Stopped), "stopped before it ended", "そのほか"),
        ];
        for (case, came, why, kind) in cases {
            with_tx(|tx| {
                let (p, run) = a_script_step(tx);
                let opening = open_the_script(tx, &p, &run);
                let next = crate::ops::automation_report::script_ran(tx, opening.run_step.id, &came, &[])
                    .expect("recorded");
                assert!(matches!(next, crate::ops::automation_report::Next::Halted(_)), "{case}: {next:?}");
                let ended = read::automation_run_step(tx.conn(), opening.run_step.id).expect("read").expect("row");
                assert_eq!(ended.exit_id, crate::ops::test_support::way_out(tx, ended.id, ERROR_EXIT), "{case}");
                assert!(ended.report.contains(why), "{case}: {}", ended.report);
                assert_eq!(ended.output_tail, "out\nerr\n", "{case}");
                assert_eq!(failure_said(tx, &ended), said(kind, &ended.report), "{case}");
            });
        }
    }

    /// **A script step nobody waits for any more, with nothing kept of it, leaves by the error way out**
    /// (`AMB-D-1237`, `AMB-D-1234`), saying so, with "any other" as how it fell over — and is the step the
    /// watch finds under way only until then.
    #[test]
    fn a_script_step_nobody_waits_for_leaves_by_the_error_way_out() {
        use crate::ops::automation_builtin::{standing, under_way};
        use crate::ops::automation_report::{script_lost, Next, SCRIPT_LOST};
        with_tx(|tx| {
            let (p, run) = a_script_step(tx);
            assert!(under_way(tx.conn(), run.id).expect("read").is_none(), "nothing is under way between two steps");
            let opening = open_the_script(tx, &p, &run);
            let found = under_way(tx.conn(), run.id).expect("read").expect("under way");
            assert_eq!(found.id, opening.run_step.id);
            assert!(standing(tx.conn(), &found).expect("read").script, "it is a script step");
            let next = script_lost(tx, opening.run_step.id).expect("ended");
            assert!(matches!(next, Next::Halted(_)), "{next:?}");
            let ended = read::automation_run_step(tx.conn(), opening.run_step.id).expect("read").expect("row");
            assert_eq!(ended.exit_id, crate::ops::test_support::way_out(tx, ended.id, ERROR_EXIT));
            assert_eq!(ended.report, SCRIPT_LOST);
            assert_eq!(failure_said(tx, &ended), said("そのほか", SCRIPT_LOST));
            assert!(under_way(tx.conn(), run.id).expect("read").is_none(), "nothing is under way once it ended");
            assert!(script_lost(tx, opening.run_step.id).is_err(), "a step that ended is not ended twice");
        });
    }

    /// **What Amenbo put down on the error way out of a step that fell over** (`AMB-D-1234`), each as
    /// `<output>=<what it holds>` — and that nothing else was put down.
    fn failure_said(tx: &WriteTx<'_>, run_step: &AutomationRunStep) -> Vec<String> {
        let written = put_down(tx, run_step);
        let error = crate::ops::test_support::way_out(tx, run_step.id, ERROR_EXIT);
        assert!(written.iter().all(|(_, v)| v.exit_id == error), "only on the error way out: {written:?}");
        written.into_iter().map(|(name, v)| format!("{name}={}", v.value.unwrap_or_default())).collect()
    }

    /// What [`failure_said`] reads for a failure of `kind`, reported as `report`.
    fn said(kind: &str, report: &str) -> [String; 2] {
        [format!("種類={kind}"), format!("理由={report}")]
    }

    /// **How a script fell over reaches the step its error way out leads to** (`AMB-D-1234`): the kind
    /// and the reason, carried out of the action with no wire drawn inside it, along wires drawn from the
    /// action's error way out on the automation's picture. A time the failure does not say reaches
    /// nothing.
    #[test]
    fn how_a_script_fell_over_reaches_the_step_its_error_way_out_leads_to() {
        use crate::model::AutomationOwner;
        use crate::ops::automation_script::Ended as Came;
        with_tx(|tx| {
            let p = picture(tx, true, true);
            let step = crate::ops::test_support::only_step(tx, &p.second_action);
            let program = std::env::current_exe().expect("the test binary").to_string_lossy().into_owned();
            let script = automation::NewScript { program, args: Vec::new(), timeout_minutes: None };
            automation::step_update(tx, step.id, None, None, None, None, None, None, None, None, None, Some(Some(script)), None, None)
                .expect("make it a script");
            let (third_action, third) =
                crate::ops::test_support::mk_placed(tx, &p.automation, "記録する", "write down why it fell over", "claude");
            let on = AutomationPictureOwner::Automation;
            for (from, to) in [("種類", "種別"), ("理由", "なぜ"), ("時刻", "いつ")] {
                mk_in(tx, &third_action, to, AutomationPortKind::Value, false);
                automation::wire_add(tx, on, p.second.id, Some(ERROR_EXIT), from, third.id, to)
                    .expect("a wire from what Amenbo fills");
            }
            let error = crate::ops::test_support::exit_id(tx, AutomationOwner::Action, p.second_action.id, Some(ERROR_EXIT));
            let line = read::automation_edges_of(tx.conn(), on, p.automation.id)
                .expect("edges")
                .into_iter()
                .find(|e| e.from_id == p.second.id && e.exit_id == error)
                .expect("the line from the error way out");
            automation::edge_update(tx, line.id, Some(EdgeTarget::Go(third.id)), None).expect("on to the one that writes it down");
            automation::edge_add(tx, on, third.id, None, EdgeTarget::Done, None).expect("closes");
            let task = crate::ops::test_support::mk_task_in(tx, "スクリプトで見る", Some(p.automation.project_id));
            let run = a_run(tx, &p.automation);
            let first = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
            crate::ops::automation_report::take(tx, first.run_step.id, task).expect("take");
            reported(tx, &first.run_step, "found", "Found one thing.", "the note");
            let opening = open_the_script(tx, &p, &run);

            crate::ops::automation_report::script_ran(tx, opening.run_step.id, &ran(Came::Failed(exit_code(4))), &[])
                .expect("recorded");

            let ended = read::automation_run_step(tx.conn(), opening.run_step.id).expect("read").expect("row");
            let why = "the program ended with exit code 4";
            assert_eq!(failure_said(tx, &ended), said("終了コード", why), "no time is said");
            let next = ready(open(tx, run.id, def_of(tx, &run, &third).key(), None).expect("open"));
            assert!(next.text.contains("- 種別: 終了コード"), "{}", next.text);
            assert!(next.text.contains(&format!("- なぜ: {why}")), "{}", next.text);
            assert!(!next.text.contains("- いつ:"), "{}", next.text);
        });
    }

    // ───────────────────────── a clean room ─────────────────────────

    /// **The picture with its second spot run in a clean room** (`AMB-D-1226`), handed the note on a
    /// wire and two files to read, and the run brought up to that spot.
    fn a_clean_room_step(tx: &WriteTx<'_>) -> (Picture, AutomationRun) {
        a_clean_room_step_with(tx, |_, _| {})
    }

    /// [`a_clean_room_step`], its step given more by `more` before the run is launched.
    fn a_clean_room_step_with(tx: &WriteTx<'_>, more: impl FnOnce(&WriteTx<'_>, &Picture)) -> (Picture, AutomationRun) {
        let (p, run, _) = a_clean_room_step_on_a_task(tx, more);
        (p, run)
    }

    /// [`a_clean_room_step_with`], the run on a task that carries notes, a decision, a comment and a
    /// file — [`a_task_with_its_context`], whose ids it answers — so a test can look for each of them.
    fn a_clean_room_step_on_a_task(
        tx: &WriteTx<'_>,
        more: impl FnOnce(&WriteTx<'_>, &Picture),
    ) -> (Picture, AutomationRun, (i64, i64, i64, i64)) {
        let p = picture(tx, true, true);
        let step = crate::ops::test_support::only_step(tx, &p.second_action);
        automation::step_update(tx, step.id, None, None, None, None, None, None, None, None, None, None, None, Some(true))
            .expect("run it in a clean room");
        // Claude Code is the one provider a clean room is started on (`AMB-D-1226`).
        automation::placement_step_set(tx, p.second.id, step.id, "claude-code", None).expect("its agent");
        more(tx, &p);
        let spec = automation::step_file_add(tx, step.id, "仕様", "docs/spec.md").expect("a file to read");
        let memo = automation::step_file_add(tx, step.id, "メモ", "memo.md").expect("another file to read");
        // Whoever builds a clean-room step decides where each of its files goes inside the room
        // (`AMB-D-1240`), folders and all.
        let note = read::automation_port_by_name(
            tx.conn(),
            crate::model::AutomationPortOwner::Step,
            step.id,
            AutomationPortDirection::In,
            "note",
        )
        .expect("read")
        .expect("the step's input");
        automation::port_update(tx, note.id, None, None, None, None, None, Some(Some("in/note.md")), None).expect("its path");
        automation::step_file_update(tx, spec.id, None, None, Some(Some("docs/spec.md"))).expect("its path");
        automation::step_file_update(tx, memo.id, None, None, Some(Some("memo.md"))).expect("its path");
        let context = a_task_with_its_context(tx, &p);
        let run = a_run(tx, &p.automation);
        let first = ready(open(tx, run.id, def_of(tx, &run, &p.first).key(), None).expect("open"));
        assert!(first.room.is_none(), "a step not run in a clean room has no room");
        crate::ops::automation_report::take(tx, first.run_step.id, context.0).expect("take");
        reported(tx, &first.run_step, "found", "Found one thing.", "the note");
        (p, run, context)
    }

    /// **A clean-room step is told its own prompt and where its files lie, and nothing else**
    /// (`AMB-D-1229`): every file put down in its room by the name it was put down as, and a file of its
    /// own to name its way out in — none of them the same — with no preamble and no way back to Amenbo.
    #[test]
    fn a_clean_room_step_is_told_its_prompt_and_its_room_and_nothing_else() {
        with_tx(|tx| {
            let (p, run) = a_clean_room_step(tx);
            let opening = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
            let room = opening.room.as_ref().expect("a room");
            let names = opening.room_names.as_ref().expect("its names");

            let as_read: Vec<(&str, &str)> = names.read.iter().map(|f| (f.name.as_str(), f.room.as_str())).collect();
            let as_put: Vec<(&str, &str)> = room.files.iter().map(|f| (f.name.as_str(), f.placed_as.as_str())).collect();
            assert_eq!(as_read, as_put, "everything put down is read, by the name it was put down as");
            assert_eq!(as_read, [("note", "in/note.md"), ("仕様", "docs/spec.md"), ("メモ", "memo.md")], "at the paths decided");
            assert_eq!(names.exit, "exit.txt", "a name of Amenbo's own");
            assert!(room.files.iter().all(|f| f.placed_as != names.exit), "no two alike");
            let exits: Vec<RunDefExit> = serde_json::from_str(&opening.run_def.exits).expect("exits");
            assert_eq!(opening.text, clean_room_prompt(tx, &opening.run_def, &exits, names).expect("told"));
            assert_eq!(
                names.outs.len(),
                exits.iter().filter(|e| e.name != ERROR_EXIT).map(|e| e.outs.len()).sum::<usize>(),
                "a file for each output of each way out but the error one",
            );
            for (name, placed) in as_put {
                assert!(opening.text.contains(&format!("- {name}: {placed}")), "{}", opening.text);
            }
            assert!(opening.text.contains(&names.exit), "{}", opening.text);
            assert!(!opening.text.contains("step-done"), "no way back to Amenbo: {}", opening.text);
            assert!(!opening.text.contains("Found one thing."), "nothing of the run so far: {}", opening.text);
        });
    }

    /// **A test run makes no room for a clean-room step, and shows its text with the paths it decided**
    /// (`AMB-D-1240`): each file to read and each file output at the path the step decided, the way out
    /// in `exit.txt` and a value output in `out-<n>.txt`, as a launch names them. The execution is given
    /// no room's path, and the text reads the same each time.
    #[test]
    fn a_test_run_makes_no_room_and_names_the_files_by_the_paths_decided() {
        let rehearsed = || {
            let mut told = String::new();
            with_tx(|tx| {
                let (p, run) = a_clean_room_step_with_outputs(tx, [Some("out/summary.md"), Some("notes.txt")]);
                let opened = open_rehearsing(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open");
                let opening = ready(opened);
                let names = opening.room_names.as_ref().expect("its names");
                let as_read: Vec<(&str, &str)> = names.read.iter().map(|f| (f.name.as_str(), f.room.as_str())).collect();
                assert_eq!(as_read, [("note", "in/note.md"), ("仕様", "docs/spec.md"), ("メモ", "memo.md")], "at the paths decided");
                assert_eq!(names.exit, "exit.txt");
                let outs: Vec<&str> = names.outs.iter().map(|o| o.room.as_str()).collect();
                assert_eq!(outs, ["out/summary.md", "out-2.txt", "notes.txt"]);
                for line in ["- note: in/note.md", "- 仕様: docs/spec.md", "- メモ: memo.md", "to exit.txt."] {
                    assert!(opening.text.contains(line), "{line}: {}", opening.text);
                }
                assert!(!opening.text.contains("file-1"), "no sample name: {}", opening.text);
                let exits: Vec<RunDefExit> = serde_json::from_str(&opening.run_def.exits).expect("exits");
                assert_eq!(opening.text, clean_room_prompt(tx, &opening.run_def, &exits, names).expect("told"));
                for file in &names.read {
                    assert!(opening.text.contains(&format!("- {}: {}", file.name, file.room)), "{}", opening.text);
                }
                assert!(!opening.text.contains("Found one thing."), "nothing of the run so far: {}", opening.text);
                assert_eq!(opening.run_step.room, "", "no room is chosen");
                let row = read::automation_run_step(tx.conn(), opening.run_step.id).expect("read").expect("row");
                assert_eq!(row.room, "", "nor written down");
                told = opening.text;
            });
            told
        };
        assert_eq!(rehearsed(), rehearsed(), "the same each time");
    }

    /// **A clean-room step is handed nothing it was not handed as a file or written into its prompt**,
    /// even switched to be handed everything (`AMB-D-1225`, `AMB-D-1229`): no preamble, none of its
    /// settings' answers, nothing of the task — its notes, decisions, comments and files — nothing of
    /// the run so far, and no list of what it was handed. Its run definition carries the switches off,
    /// and the task's file is not put down in its room.
    #[test]
    fn a_clean_room_step_is_handed_nothing_of_the_task_the_run_or_its_settings() {
        with_tx(|tx| {
            let (p, run, (task, decision, comment, file)) = a_clean_room_step_on_a_task(tx, |tx, p| {
                let step = crate::ops::test_support::only_step(tx, &p.second_action);
                let on = Some(true);
                automation::step_update(tx, step.id, None, None, None, None, None, on, on, on, on, None, None, None)
                    .expect("switch everything on");
                let kind = crate::model::AutomationCfgKind::Text;
                automation::cfg_add(tx, p.second_action.id, "観点", kind, true, None).expect("a setting");
                automation::cfg_set(tx, p.second.id, "観点", Some("\"速さ\"")).expect("answer it");
            });
            let def = def_of(tx, &run, &p.second);
            assert_eq!(
                (def.show_history, def.show_notes, def.show_decisions, def.show_comments),
                (false, false, false, false),
                "a clean room goes without what the switches hand"
            );
            let opening = ready(open(tx, run.id, def.key(), None).expect("open"));
            let text = &opening.text;

            assert!(text.contains("fix what the note says"), "its own prompt: {text}");
            let preamble = crate::agents::preamble(crate::config::Paths::command_name());
            for left_out in [
                preamble.trim(),
                UNWATCHED,
                "## Your settings",
                "観点",
                "速さ",
                "## The task this run is on",
                format!("AMB-T-{task}").as_str(),
                "直すもの",
                "壊れた所を直す",
                format!("AMB-D-{decision}").as_str(),
                "直し方を決めた",
                "こう直す",
                format!("AMB-TC-{comment}").as_str(),
                "ここも見て",
                format!("AMB-ATT-{file}").as_str(),
                "明細.csv",
                "## What has happened so far",
                "Found one thing.",
                "## What you have been handed",
                "- note: the note",
                "## What to do",
            ] {
                assert!(!text.contains(left_out), "{left_out:?} is not handed: {text}");
            }
            let room = opening.room.as_ref().expect("a room");
            let names: Vec<&str> = room.files.iter().map(|f| f.name.as_str()).collect();
            assert_eq!(names, ["note", "仕様", "メモ"], "its input and its files to read, and nothing of the task");
        });
    }

    /// **A clean-room step the run starts at is not handed what the trigger handed on** (`AMB-D-1229`):
    /// not its title, notes, data or files, in the text or in the room.
    #[test]
    fn a_clean_room_step_the_run_starts_at_is_not_handed_what_the_trigger_handed_on() {
        with_tx(|tx| {
            let p = picture(tx, false, true);
            let step = crate::ops::test_support::only_step(tx, &p.second_action);
            automation::step_update(tx, step.id, None, None, None, None, None, None, None, None, None, None, None, Some(true))
                .expect("run it in a clean room");
            automation::placement_step_set(tx, p.second.id, step.id, "claude-code", None).expect("its agent");
            crate::ops::test_support::start_at(tx, p.automation.id, p.second.id);
            let run = a_run(tx, &p.automation);
            let file = handed_by_a_trigger(tx, &run);

            let opening = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
            let text = &opening.text;
            assert!(text.contains("fix what the note says"), "its own prompt: {text}");
            for left_out in [
                START_HEADING,
                "issue #123",
                "落ちるテストを直す",
                "\"issue\"",
                format!("AMB-ATT-{}", file.id).as_str(),
                "issue.md",
            ] {
                assert!(!text.contains(left_out), "{left_out:?} is not handed: {text}");
            }
            let room = opening.room.as_ref().expect("a room");
            assert!(
                room.files.iter().all(|f| f.name == "note"),
                "nothing the trigger handed on is put down: {:?}",
                room.files
            );
        });
    }

    /// The working folder with `docs/spec.md` and `memo.md` in it where `files`, and a blob store.
    fn a_room_on_disk(tag: &str, files: bool) -> (std::path::PathBuf, crate::blob::BlobStore) {
        let dir = amenbo_scratch::scratch(&format!("clean-room-{tag}"));
        std::fs::create_dir_all(dir.join("work").join("docs")).expect("work");
        if files {
            std::fs::write(dir.join("work").join("docs").join("spec.md"), "仕様です").expect("spec");
            std::fs::write(dir.join("work").join("memo.md"), "メモです").expect("memo");
        }
        let blobs = crate::blob::BlobStore::at(dir.join("blobs"));
        (dir, blobs)
    }

    /// Make the step's room where it was chosen, put its files down in it, and write down what came of
    /// it, as the store does.
    fn placed(
        tx: &WriteTx<'_>,
        opening: &Opening,
        dir: &std::path::Path,
        blobs: &crate::blob::BlobStore,
    ) -> Option<crate::ops::automation_report::Next> {
        let room = opening.room.as_ref().expect("a clean-room step has a room");
        let at = std::path::Path::new(&opening.run_step.room);
        crate::tmpdir::make_room(at).expect("the room is made");
        let placing = room.place(at, Some(dir.join("work").as_path()), blobs).expect("put down");
        let kept: Vec<_> = placing
            .placed
            .iter()
            .map(|one| one.read.as_deref().map(|path| blobs.ingest_path(path).expect("ingest")))
            .collect();
        crate::ops::automation_report::room_placed(tx, opening.run_step.id, &placing, &kept).expect("recorded")
    }

    /// **A clean-room step is handed its input and its files to read at the paths it decided, and what
    /// was put down is kept on its execution**: the name each was declared under and the path it was put
    /// down at, the input's port, and each file to read's path and what it held — none of them put down
    /// empty.
    #[test]
    fn a_clean_room_step_keeps_what_was_put_down_in_its_room() {
        with_tx(|tx| {
            let (p, run) = a_clean_room_step(tx);
            let opening = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
            let room = opening.room.clone().expect("a room");
            let names: Vec<&str> = room.files.iter().map(|f| f.name.as_str()).collect();
            assert_eq!(names, ["note", "仕様", "メモ"], "the input first, then the files to read");
            let paths: Vec<&str> = room.files.iter().map(|f| f.placed_as.as_str()).collect();
            assert_eq!(paths, ["in/note.md", "docs/spec.md", "memo.md"], "at the paths the step decided");
            let (dir, blobs) = a_room_on_disk("kept", true);

            assert!(placed(tx, &opening, &dir, &blobs).is_none(), "the step goes on to start its agent");

            let after = read::automation_run_step(tx.conn(), opening.run_step.id).expect("read").expect("row");
            assert_eq!(after.status, AutomationRunStepStatus::Running);
            let kept = after.placed_files();
            let as_named: Vec<(&str, &str)> = kept.iter().map(|f| (f.name.as_str(), f.placed_as.as_str())).collect();
            let as_put: Vec<(&str, &str)> = room.files.iter().map(|f| (f.name.as_str(), f.placed_as.as_str())).collect();
            assert_eq!(as_named, as_put, "each name, and the path it was put down at");
            assert_eq!(
                std::fs::read(std::path::Path::new(&after.room).join("docs/spec.md")).expect("in its folder"),
                "仕様です".as_bytes()
            );
            let note = def_of(tx, &run, &p.second).port_name(kept[0].port_id.expect("the input's port"));
            assert_eq!(note.as_deref(), Some("note"));
            assert_eq!(
                (kept[0].path.as_deref(), kept[0].attachment_id, kept[0].emptied),
                (None, None, false),
                "an input's own record keeps what it held"
            );
            assert_eq!((kept[1].path.as_deref(), kept[1].emptied), (Some("docs/spec.md"), false));
            let spec = read::attachment(tx.conn(), kept[1].attachment_id.expect("what it held is kept"))
                .expect("read")
                .expect("the attachment");
            assert_eq!((spec.target_type, spec.target_id), (AttachmentTarget::AutomationRunStep, after.id));
            assert_eq!(spec.filename.as_deref(), Some("spec.md"));
            assert_eq!(blobs.read(&spec.blob_hash.expect("a blob")).expect("bytes"), "仕様です".as_bytes());
            assert_eq!((kept[2].path.as_deref(), kept[2].emptied), (Some("memo.md"), false));
            let memo = read::attachment(tx.conn(), kept[2].attachment_id.expect("what it held is kept"))
                .expect("read")
                .expect("the attachment");
            assert_eq!(blobs.read(&memo.blob_hash.expect("a blob")).expect("bytes"), "メモです".as_bytes());
            crate::tmpdir::clear_room(std::path::Path::new(&after.room));
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    /// **A file the step reads that is not there sends the step out by the error way out**, no agent
    /// started on it, and the report names each file and where it was looked for.
    #[test]
    fn a_clean_room_step_without_a_file_it_reads_leaves_by_the_error_way_out() {
        with_tx(|tx| {
            let (p, run) = a_clean_room_step(tx);
            let opening = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
            let (dir, blobs) = a_room_on_disk("missing", false);

            let next = placed(tx, &opening, &dir, &blobs).expect("the step has ended");

            assert!(matches!(next, crate::ops::automation_report::Next::Halted(_)), "{next:?}");
            let ended = read::automation_run_step(tx.conn(), opening.run_step.id).expect("read").expect("row");
            assert_eq!(ended.exit_id, crate::ops::test_support::way_out(tx, ended.id, ERROR_EXIT));
            assert!(ended.report.contains("\"仕様\" (docs/spec.md"), "{}", ended.report);
            assert!(ended.report.contains("\"メモ\" (memo.md"), "{}", ended.report);
            assert_eq!(failure_said(tx, &ended), said("起動できない", &ended.report));
            assert!(ended.placed_files().is_empty(), "nothing was put down");
            let room = std::path::PathBuf::from(&ended.room);
            assert_eq!(std::fs::read_dir(&room).expect("room").count(), 0);
            assert_eq!(tx.queued_rooms(), std::slice::from_ref(&room), "the room goes with the step");
            crate::tmpdir::clear_room(&room);
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    /// **A clean-room step is given a room of its own** as it is opened: a random name under the
    /// temporary folder, outside git and beside a script's folder, kept on its execution. A step not run
    /// in one is given none.
    #[test]
    fn a_clean_room_step_is_given_a_room_of_its_own() {
        with_tx(|tx| {
            let (p, run) = a_clean_room_step(tx);
            let first = read::automation_run_steps_of(tx.conn(), run.id).expect("steps").remove(0);
            assert_eq!(first.room, "", "a step not run in a clean room has no room");
            let opening = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));

            let room = std::path::Path::new(&opening.run_step.room);
            let name = room.file_name().and_then(|n| n.to_str()).expect("a name");
            assert!(name.starts_with(crate::tmpdir::ROOM_PREFIX), "{name}");
            assert!(!room.exists(), "only its place is chosen while the store is written");
            let kept = read::automation_run_step(tx.conn(), opening.run_step.id).expect("read").expect("row");
            assert_eq!(kept.room, opening.run_step.room, "kept on the execution");
            let up = std::fs::canonicalize(room.parent().expect("a parent")).expect("the temporary folder");
            assert!(!up.ancestors().any(|a| a.join(".git").exists()), "outside git: {}", up.display());
            assert!(tx.queued_rooms().is_empty(), "nothing goes while the step is under way");
        });
    }

    /// A clean-room step opened and its files put down in its room, which is answered with it.
    fn in_its_room(tx: &WriteTx<'_>, tag: &str) -> (AutomationRun, Opening, std::path::PathBuf) {
        let (p, run) = a_clean_room_step(tx);
        let opening = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
        let (dir, blobs) = a_room_on_disk(tag, true);
        assert!(placed(tx, &opening, &dir, &blobs).is_none(), "the step goes on");
        std::fs::remove_dir_all(&dir).ok();
        let room = std::path::PathBuf::from(&opening.run_step.room);
        assert_eq!(std::fs::read_dir(&room).expect("room").count(), 3, "its files are down");
        (run, opening, room)
    }

    /// **The room goes however the step ends** (`AMB-D-1226`): by its way out, stopped or canceled
    /// with its run, failed with its run, fallen over on its own, or caught by the sweep after the app
    /// went down. Each lets it go to be removed once the operation commits.
    #[test]
    fn a_clean_room_step_lets_its_room_go_however_it_ends() {
        use crate::ops::automation_stop::{self as stop, Ending};
        type Close = fn(&WriteTx<'_>, &AutomationRun, &Opening);
        let cases: [(&str, Close); 5] = [
            ("left by its way out", |tx: &WriteTx<'_>, _: &AutomationRun, o: &Opening| {
                crate::ops::automation_report::done(tx, o.run_step.id, None, "Fixed it.").expect("done");
            }),
            ("force-canceled", |tx: &WriteTx<'_>, run: &AutomationRun, _: &Opening| {
                stop::stop(tx, run.id, Ending::Canceled).expect("stop");
            }),
            ("failed with nowhere left to go", |tx: &WriteTx<'_>, run: &AutomationRun, _: &Opening| {
                stop::stop(tx, run.id, Ending::Failed(crate::model::AutomationStoppedReason::NoWayOn)).expect("fail");
            }),
            ("its program ended on its own", |tx: &WriteTx<'_>, _: &AutomationRun, o: &Opening| {
                stop::step_ended(tx, o.run_step.id).expect("ended").expect("the run failed");
            }),
            ("caught by the sweep", |tx: &WriteTx<'_>, _: &AutomationRun, _: &Opening| {
                assert_eq!(stop::sweep(tx).expect("sweep").len(), 1);
            }),
        ];
        for (case, close) in cases {
            with_tx(|tx| {
                let (run, opening, room) = in_its_room(tx, "ends");
                assert!(tx.queued_rooms().is_empty(), "{case}: nothing goes while it is under way");

                close(tx, &run, &opening);

                let after = read::automation_run_step(tx.conn(), opening.run_step.id).expect("read").expect("row");
                assert_ne!(after.status, AutomationRunStepStatus::Running, "{case}");
                assert_eq!(tx.queued_rooms(), std::slice::from_ref(&room), "{case}: the room goes with the step");
                crate::tmpdir::clear_room(&room);
            });
        }
    }

    /// What a clean-room step's agent came to, exited with `code`.
    fn left(code: i32, exit_written: Option<&str>, output_tail: &str) -> crate::ops::automation_report::RoomLeft {
        crate::ops::automation_report::RoomLeft {
            ended: crate::ops::automation_report::AgentEnded::Exited(exit_code(code)),
            exit_written: exit_written.map(str::to_string),
            output_tail: output_tail.to_string(),
            exit_file: String::new(),
            outs: Vec::new(),
            folder: None,
        }
    }

    /// **A clean-room step leaves by the way out its agent wrote in its way-out file**, the spaces and
    /// line breaks around it dropped, and by the done way out where it wrote none — the end of what it
    /// printed kept, and its room let go.
    #[test]
    fn a_clean_room_step_leaves_by_the_way_out_its_agent_wrote() {
        let cases = [("no file", None), ("the name alone", Some("完了")), ("spaces and line breaks around it", Some(" \t完了\r\n\n"))];
        for (case, written) in cases {
            with_tx(|tx| {
                let (_, opening, room) = in_its_room(tx, "left");
                let tail = "{\"type\":\"result\",\"is_error\":false,\"result\":\"直しました\"}\n";

                crate::ops::automation_report::room_left(tx, opening.run_step.id, &left(0, written, tail), &[])
                    .expect("recorded");

                let ended = read::automation_run_step(tx.conn(), opening.run_step.id).expect("read").expect("row");
                assert_eq!(ended.status, AutomationRunStepStatus::Done, "{case}");
                assert_eq!(ended.exit_id, crate::ops::test_support::way_out(tx, ended.id, crate::model::DONE_EXIT), "{case}");
                assert_eq!(ended.report, "直しました", "{case}: the agent's last message");
                assert_eq!(ended.output_tail, tail, "{case}");
                assert_eq!(tx.queued_rooms(), std::slice::from_ref(&room), "{case}: the room goes with the step");
                crate::tmpdir::clear_room(&room);
            });
        }
    }

    /// **A clean-room step whose agent failed, or wrote no way out the step declares, leaves by the error
    /// way out** — not started, exited other than with 0, a `result` line that says it is an error (as
    /// one not logged in ends), a way-out file left empty, or one naming something else, the error way
    /// out included. The report says why, with what the last `result` line says after it, and carries
    /// what the file held; the end of what it printed is kept.
    #[test]
    fn a_clean_room_step_whose_agent_failed_or_named_no_way_out_leaves_by_the_error_way_out() {
        use crate::ops::automation_report::{AgentEnded, RoomLeft};
        let login = "{\"type\":\"system\"}\n{\"type\":\"result\",\"is_error\":true,\"result\":\"Invalid API key · Please run /login\"}\n";
        let cases = vec![
            (
                "not started",
                RoomLeft { ended: AgentEnded::NotStarted("No such file".into()), ..left(0, None, "") },
                "could not be started: No such file",
                "起動できない",
            ),
            ("exited with 1, its file not read", left(1, Some("完了"), "out\nerr\n"), "exit code 1", "終了コード"),
            (
                "exited with 1, its last result line saying why",
                left(1, Some("完了"), "{\"type\":\"result\",\"is_error\":true,\"result\":\" There's an issue with the model \"}\n"),
                "the agent ended with exit code 1: There's an issue with the model",
                "終了コード",
            ),
            ("not logged in", left(0, Some("完了"), login), "ended with an error: Invalid API key · Please run /login", "そのほか"),
            ("empty", left(0, Some(" \n\n"), ""), "left its way-out file empty", "出力が不正"),
            ("quoted", left(0, Some("「完了」\n"), ""), "What it wrote:\n「完了」\n", "出力が不正"),
            ("another word", left(0, Some("直した"), ""), "What it wrote:\n直した", "出力が不正"),
            ("the error way out", left(0, Some(ERROR_EXIT), ""), "What it wrote:\n*", "出力が不正"),
        ];
        for (case, came, why, kind) in cases {
            with_tx(|tx| {
                let (_, opening, room) = in_its_room(tx, "failed");

                let next = crate::ops::automation_report::room_left(tx, opening.run_step.id, &came, &[]).expect("recorded");

                assert!(matches!(next, crate::ops::automation_report::Next::Halted(_)), "{case}: {next:?}");
                let ended = read::automation_run_step(tx.conn(), opening.run_step.id).expect("read").expect("row");
                assert_eq!(ended.exit_id, crate::ops::test_support::way_out(tx, ended.id, ERROR_EXIT), "{case}");
                assert!(ended.report.contains(why), "{case}: {}", ended.report);
                assert_eq!(failure_said(tx, &ended), said(kind, &ended.report), "{case}");
                assert_eq!(ended.output_tail, came.output_tail, "{case}");
                assert_eq!(tx.queued_rooms(), std::slice::from_ref(&room), "{case}: the room goes with the step");
                crate::tmpdir::clear_room(&room);
            });
        }
    }

    /// **A clean-room step whose agent hit its usage limit hands on the limit kind and the time it lifts**
    /// through its error way out (`AMB-D-1234`), whether it exited other than with 0 or ended on a
    /// `result` line that is an error — the time in RFC 3339 UTC, as the built-in "wait" reads it, and
    /// none where what it printed holds none. A warning is no limit. The lines are stand-ins for Claude
    /// Code's stream-json (`AMB-D-1169`).
    #[test]
    fn a_clean_room_step_whose_agent_hit_its_usage_limit_hands_on_the_limit_and_when_it_lifts() {
        let limited = "{\"type\":\"assistant\",\"api_error\":\"usage_limit_reached\",\"api_error_params\":{\"rate_limit_info\":{\"status\":\"rejected\",\"resetsAt\":1793903400}},\"error\":\"rate_limit\"}\n\
                       {\"type\":\"result\",\"is_error\":true,\"result\":\"You've hit your limit\"}\n";
        let rejected = "{\"type\":\"rate_limit_event\",\"rate_limit_info\":{\"status\":\"rejected\",\"resetsAt\":1793903400}}\n\
                        {\"type\":\"result\",\"is_error\":true,\"result\":\"You've hit your limit\"}\n";
        let no_time = "{\"type\":\"rate_limit_event\",\"rate_limit_info\":{\"status\":\"rejected\"}}\n";
        let warned = "{\"type\":\"rate_limit_event\",\"rate_limit_info\":{\"status\":\"allowed_warning\",\"resetsAt\":1793903400}}\n\
                      {\"type\":\"result\",\"is_error\":true,\"result\":\"There's an issue with the model\"}\n";
        let at = Some("2026-11-05T18:30:00Z");
        let cases = [
            ("exited with 1 on api_error", left(1, Some("完了"), limited), "exit code 1: You've hit your limit", "上限", at),
            ("a result line that is an error, after a rejected event", left(0, Some("完了"), rejected), "ended with an error", "上限", at),
            ("exited with 1, no resetsAt", left(1, None, no_time), "exit code 1", "上限", None),
            ("a warning", left(1, None, warned), "exit code 1", "終了コード", None),
        ];
        for (case, came, why, kind, until) in cases {
            with_tx(|tx| {
                let (_, opening, room) = in_its_room(tx, "limited");

                let next = crate::ops::automation_report::room_left(tx, opening.run_step.id, &came, &[]).expect("recorded");

                assert!(matches!(next, crate::ops::automation_report::Next::Halted(_)), "{case}: {next:?}");
                let ended = read::automation_run_step(tx.conn(), opening.run_step.id).expect("read").expect("row");
                assert_eq!(ended.exit_id, crate::ops::test_support::way_out(tx, ended.id, ERROR_EXIT), "{case}");
                assert!(ended.report.contains(why), "{case}: {}", ended.report);
                let mut expected = said(kind, &ended.report).to_vec();
                expected.extend(until.map(|t| format!("時刻={t}")));
                assert_eq!(failure_said(tx, &ended), expected, "{case}");
                crate::tmpdir::clear_room(&room);
            });
        }
    }

    /// The clean-room step of [`a_clean_room_step`], its done way out handing on a file it requires, a
    /// value, and a file it may go without, each file output at `paths` inside the room (`None`: no path).
    fn a_clean_room_step_with_outputs(
        tx: &WriteTx<'_>,
        paths: [Option<&'static str>; 2],
    ) -> (Picture, AutomationRun) {
        use crate::model::{AutomationOwner, AutomationPortOwner, DONE_EXIT};
        a_clean_room_step_with(tx, move |tx, p| {
            let done = Some(DONE_EXIT);
            crate::ops::test_support::mk_out(tx, &p.second_action, done, "summary", AutomationPortKind::File, true);
            crate::ops::test_support::mk_out(tx, &p.second_action, done, "score", AutomationPortKind::Value, true);
            crate::ops::test_support::mk_out(tx, &p.second_action, done, "notes", AutomationPortKind::File, false);
            let step = crate::ops::test_support::only_step(tx, &p.second_action);
            let exit = read::automation_exit_by_name(tx.conn(), AutomationOwner::Step, step.id, done)
                .expect("read")
                .expect("the done way out");
            for (name, path) in ["summary", "notes"].into_iter().zip(paths) {
                let Some(path) = path else { continue };
                let port = read::automation_port_by_name(
                    tx.conn(),
                    AutomationPortOwner::Exit,
                    exit.id,
                    AutomationPortDirection::Out,
                    name,
                )
                .expect("read")
                .expect("the output");
                automation::port_update(tx, port.id, None, None, None, None, None, Some(Some(path)), None).expect("its path");
            }
        })
    }

    /// **A clean-room step's file outputs are written at the paths it decided, and the files Amenbo
    /// names keep clear of them** (`AMB-D-1240`): the way-out file and a value output take `exit.txt`
    /// and `out-<n>.txt`, numbered where one would be the same as a path decided but for case, or a
    /// folder of one. The text the agent is told says so.
    #[test]
    fn a_clean_room_steps_outputs_are_written_at_the_paths_it_decided() {
        with_tx(|tx| {
            let (p, run) = a_clean_room_step_with_outputs(tx, [Some("EXIT.txt"), Some("out-2.txt/notes.md")]);
            let opening = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
            let names = opening.room_names.as_ref().expect("its names");

            let outs: Vec<&str> = names.outs.iter().map(|o| o.room.as_str()).collect();
            assert_eq!(outs, ["EXIT.txt", "out-2-2.txt", "out-2.txt/notes.md"]);
            assert_eq!(names.exit, "exit-2.txt");
            for line in ["- note: in/note.md", "- 仕様: docs/spec.md", "to exit-2.txt.", "summary (file, required) to EXIT.txt"] {
                assert!(opening.text.contains(line), "{line}: {}", opening.text);
            }
            assert!(opening.text.contains("score (value, required) to out-2-2.txt"), "{}", opening.text);
            assert!(opening.text.contains("notes (file) to out-2.txt/notes.md"), "{}", opening.text);
        });
    }

    /// The clean-room step of [`a_clean_room_step`], also handed a file `drafts/a.md` to read at `a.md`
    /// and an input `draft` carrying a file it may go without, at `in/draft.md`, which nothing hands it.
    /// Its done way out hands on `summary`, rewriting `a.md`, and `redraft`, rewriting the input; a way
    /// out `again` hands on `again`, rewriting `a.md` too.
    fn a_clean_room_step_that_rewrites(tx: &WriteTx<'_>) -> (Picture, AutomationRun) {
        use crate::model::{AutomationOwner, AutomationPictureOwner, AutomationPortOwner, DONE_EXIT};
        a_clean_room_step_with(tx, |tx, p| {
            let step = crate::ops::test_support::only_step(tx, &p.second_action);
            let draft_file = automation::step_file_add(tx, step.id, "原稿", "drafts/a.md").expect("a file to read");
            automation::step_file_update(tx, draft_file.id, None, None, Some(Some("a.md"))).expect("its path");
            mk_in(tx, &p.second_action, "draft", AutomationPortKind::File, false);
            let draft = read::automation_port_by_name(tx.conn(), AutomationPortOwner::Step, step.id, AutomationPortDirection::In, "draft")
                .expect("read")
                .expect("the input");
            automation::port_update(tx, draft.id, None, None, None, None, None, Some(Some("in/draft.md")), None).expect("its path");
            mk_exit(tx, &p.second_action, "again");
            automation::edge_add(tx, AutomationPictureOwner::Automation, p.second.id, Some("again"), EdgeTarget::Done, None)
                .expect("again closes");
            let done = Some(DONE_EXIT);
            mk_out(tx, &p.second_action, done, "summary", AutomationPortKind::File, true);
            mk_out(tx, &p.second_action, done, "redraft", AutomationPortKind::File, false);
            mk_out(tx, &p.second_action, Some("again"), "again", AutomationPortKind::File, false);
            for (exit, name, rewrites) in [
                (done, "summary", AutomationRewrite::File(draft_file.id)),
                (done, "redraft", AutomationRewrite::Input(draft.id)),
                (Some("again"), "again", AutomationRewrite::File(draft_file.id)),
            ] {
                let way = read::automation_exit_by_name(tx.conn(), AutomationOwner::Step, step.id, exit)
                    .expect("read")
                    .expect("the way out");
                let port = read::automation_port_by_name(tx.conn(), AutomationPortOwner::Exit, way.id, AutomationPortDirection::Out, name)
                    .expect("read")
                    .expect("the output");
                automation::port_update(tx, port.id, None, None, None, None, None, None, Some(Some(rewrites)))
                    .expect("it rewrites");
            }
        })
    }

    /// The name of the output `out` stands for, off the way outs `opening` was opened with.
    fn out_name(opening: &Opening, out: &RoomOut) -> String {
        let exits: Vec<RunDefExit> = serde_json::from_str(&opening.run_def.exits).expect("exits");
        let exit = exits.iter().find(|e| e.id == out.exit_id).expect("its way out");
        exit.outs.iter().find(|p| p.id == out.port_id).expect("its output").name.clone()
    }

    /// Each output `opening` names, by its name, and the path in the room it is read from.
    fn rooms_by_name(opening: &Opening) -> Vec<(String, String)> {
        let names = opening.room_names.as_ref().expect("its names");
        let mut rooms: Vec<(String, String)> =
            names.outs.iter().map(|out| (out_name(opening, out), out.room.clone())).collect();
        rooms.sort();
        rooms
    }

    /// **A file output that rewrites a file of the room is read from where that file is put**
    /// (`AMB-D-1245`): a file to read or an input, the latter though nothing handed it, and two outputs
    /// of different ways out naming the same file. The text the agent is told says so, and a test run
    /// names them the same.
    #[test]
    fn a_clean_room_steps_rewriting_outputs_are_read_from_the_files_they_rewrite() {
        let expected = [("again", "a.md"), ("redraft", "in/draft.md"), ("summary", "a.md")]
            .map(|(name, room)| (name.to_string(), room.to_string()));
        with_tx(|tx| {
            let (p, run) = a_clean_room_step_that_rewrites(tx);
            let opening = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
            let placed_as: Vec<&str> = opening.room.as_ref().expect("a room").files.iter().map(|f| f.placed_as.as_str()).collect();
            assert!(!placed_as.contains(&"in/draft.md"), "the input that did not come is not put down: {placed_as:?}");

            assert_eq!(rooms_by_name(&opening), expected);
            assert_eq!(opening.room_names.as_ref().expect("its names").exit, "exit.txt");
            for line in ["summary (file, required) to a.md", "redraft (file) to in/draft.md", "again (file) to a.md"] {
                assert!(opening.text.contains(line), "{line}: {}", opening.text);
            }
        });
        with_tx(|tx| {
            let (p, run) = a_clean_room_step_that_rewrites(tx);
            let rehearsed = ready(open_rehearsing(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
            assert_eq!(rooms_by_name(&rehearsed), expected, "a test run names them the same");
        });
    }

    /// **The file an output rewrites is handed on as it lies when the step ends** (`AMB-D-1245`):
    /// unchanged, it is still the output; written where nothing was put down, it is the output; gone, or
    /// never written, the output was not written.
    #[test]
    fn a_rewritten_file_is_handed_on_as_it_lies_when_the_step_ends() {
        with_tx(|tx| {
            let (p, run) = a_clean_room_step_that_rewrites(tx);
            let opening = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
            let (dir, blobs) = a_room_on_disk("rewrites", true);
            std::fs::create_dir_all(dir.join("work").join("drafts")).expect("drafts");
            std::fs::write(dir.join("work").join("drafts").join("a.md"), "下書き").expect("the draft");
            assert!(placed(tx, &opening, &dir, &blobs).is_none(), "the step goes on");
            let room = std::path::Path::new(&opening.run_step.room);
            let outs = &opening.room_names.as_ref().expect("its names").outs;
            let held = || -> Vec<(String, Option<String>)> {
                let mut all: Vec<(String, Option<String>)> = crate::ops::automation_room::outs_written(room, outs)
                    .expect("read")
                    .iter()
                    .map(|w| {
                        let bytes = w.written.as_ref().map(|written| std::fs::read_to_string(&written.path).expect("its text"));
                        (out_name(&opening, &w.out), bytes)
                    })
                    .collect();
                all.sort();
                all
            };

            let some = |text: &str| Some(text.to_string());
            assert_eq!(
                held(),
                [("again".to_string(), some("下書き")), ("redraft".to_string(), None), ("summary".to_string(), some("下書き"))],
                "a file left as it was put down is written; a file nobody wrote is not"
            );

            std::fs::create_dir_all(room.join("in")).expect("in");
            std::fs::write(room.join("in/draft.md"), "書いた").expect("written");
            std::fs::remove_file(room.join("a.md")).expect("removed");
            assert_eq!(
                held(),
                [("again".to_string(), None), ("redraft".to_string(), some("書いた")), ("summary".to_string(), None)],
                "a file removed was not written; one written where nothing was put down is"
            );

            crate::tmpdir::clear_room(room);
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    /// **A step that meets a file it decided no path for is not opened**, launched or in a test run, and
    /// the refusal names the file.
    #[test]
    fn a_clean_room_step_with_a_file_with_no_path_is_not_opened() {
        with_tx(|tx| {
            let (p, run) = a_clean_room_step_with_outputs(tx, [Some("summary.md"), None]);
            let refused = open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect_err("refused");
            assert!(refused.to_string().contains("the output 'notes'"), "{refused}");
        });
        with_tx(|tx| {
            let (p, run) = a_clean_room_step_with_outputs(tx, [Some("summary.md"), None]);
            let refused = open_rehearsing(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect_err("refused");
            assert!(refused.to_string().contains("the output 'notes'"), "a test run makes no name up: {refused}");
        });
    }

    /// The clean-room step of [`a_clean_room_step`], its done way out handing on a file put back at
    /// `docs/out/summary.md` and a value it requires, and a file it may go without — the files written
    /// at `out/summary.md` and `notes.txt` in the room; opened, and its files put down in its room.
    fn in_its_room_with_outputs(tx: &WriteTx<'_>, tag: &str) -> (Opening, std::path::PathBuf) {
        use crate::model::{AutomationOwner, AutomationPortOwner, DONE_EXIT};
        let (p, run) = a_clean_room_step_with(tx, |tx, p| {
            let done = Some(DONE_EXIT);
            crate::ops::test_support::mk_out(tx, &p.second_action, done, "summary", AutomationPortKind::File, true);
            crate::ops::test_support::mk_out(tx, &p.second_action, done, "score", AutomationPortKind::Value, true);
            crate::ops::test_support::mk_out(tx, &p.second_action, done, "notes", AutomationPortKind::File, false);
            let step = crate::ops::test_support::only_step(tx, &p.second_action);
            let exit = read::automation_exit_by_name(tx.conn(), AutomationOwner::Step, step.id, done)
                .expect("read")
                .expect("the done way out");
            let summary = read::automation_port_by_name(
                tx.conn(),
                AutomationPortOwner::Exit,
                exit.id,
                AutomationPortDirection::Out,
                "summary",
            )
            .expect("read")
            .expect("summary");
            automation::port_update(
                tx,
                summary.id,
                None,
                None,
                None,
                Some(Some("docs/out/summary.md")),
                None,
                Some(Some("out/summary.md")),
                None,
            )
            .expect("put back");
            let notes = read::automation_port_by_name(
                tx.conn(),
                AutomationPortOwner::Exit,
                exit.id,
                AutomationPortDirection::Out,
                "notes",
            )
            .expect("read")
            .expect("notes");
            automation::port_update(tx, notes.id, None, None, None, None, None, Some(Some("notes.txt")), None).expect("its path");
        });
        let opening = ready(open(tx, run.id, def_of(tx, &run, &p.second).key(), None).expect("open"));
        let (dir, blobs) = a_room_on_disk(tag, true);
        assert!(placed(tx, &opening, &dir, &blobs).is_none(), "the step goes on");
        (opening, dir)
    }

    /// What the agent of `opening` wrote, `files` being each output's file in the room by the output's
    /// name; read out of the room and kept as the store does, to the default limits.
    fn the_agent_wrote(
        opening: &Opening,
        dir: &std::path::Path,
        files: &[(&str, &str, Option<&str>)],
        tail: &str,
    ) -> (crate::ops::automation_report::RoomLeft, Vec<Option<crate::ops::automation_room::Kept>>) {
        the_agent_wrote_within(opening, dir, files, tail, &crate::blob::CapacityPolicy::default())
    }

    /// [`the_agent_wrote`], each output's file held to `limits` as it is kept.
    fn the_agent_wrote_within(
        opening: &Opening,
        dir: &std::path::Path,
        files: &[(&str, &str, Option<&str>)],
        tail: &str,
        limits: &crate::blob::CapacityPolicy,
    ) -> (crate::ops::automation_report::RoomLeft, Vec<Option<crate::ops::automation_room::Kept>>) {
        let room = std::path::Path::new(&opening.run_step.room);
        let exits: Vec<RunDefExit> = serde_json::from_str(&opening.run_def.exits).expect("exits");
        let mut outs = Vec::new();
        for (name, in_room, held) in files {
            let (exit, port) = exits
                .iter()
                .find_map(|e| e.outs.iter().find(|p| p.name == *name).map(|p| (e, p)))
                .expect("declared");
            outs.push(RoomOut { exit_id: exit.id, port_id: port.id, room: in_room.to_string() });
            if let Some(held) = held {
                std::fs::write(room.join(in_room), held).expect("written");
            }
        }
        let read = crate::ops::automation_room::outs_written(room, &outs).expect("read");
        let blobs = crate::blob::BlobStore::at(dir.join("blobs"));
        let kept = crate::ops::automation_room::outs_kept(&read, limits, &blobs).expect("kept");
        let mut came = left(0, None, tail);
        came.exit_file = "x9y8z7.txt".to_string();
        came.outs = read;
        came.folder = Some(dir.join("work"));
        (came, kept)
    }

    /// **A clean-room step hands on what its agent wrote to the files of its outputs**: a value as its
    /// text, the spaces around it dropped; a file attached under the name of where it is put back, and
    /// copied there; a file put back nowhere attached as `<output>.<extension>`. The report is the
    /// agent's last message. In it and in the end of what it printed, a path the step decided stays as
    /// it is; the way-out file and a value output's file, which Amenbo named, are called by the name the
    /// step declared them under, the room's path before them or not.
    #[test]
    fn a_clean_room_step_hands_on_what_its_agent_wrote() {
        with_tx(|tx| {
            let (opening, dir) = in_its_room_with_outputs(tx, "outputs");
            let room = opening.run_step.room.clone();
            let down = read::automation_run_step(tx.conn(), opening.run_step.id).expect("read").expect("row");
            let note = down.placed_files().into_iter().find(|f| f.name == "note").expect("the input");
            let n = &note.placed_as;
            let tail = format!(
                "{{\"type\":\"tool_use\",\"file_path\":\"{room}/summary.md\"}}\n\
                 {{\"type\":\"tool_use\",\"file_path\":\"{room}/out-1.txt\"}}\n\
                 {{\"type\":\"result\",\"is_error\":false,\"result\":\"Read {n}, wrote summary.md and out-1.txt, and 完了 to x9y8z7.txt.\"}}\n"
            );
            let (came, kept) = the_agent_wrote(
                &opening,
                &dir,
                &[("summary", "summary.md", Some("# まとめ")), ("score", "out-1.txt", Some(" 42\n")), ("notes", "notes.txt", Some("メモ"))],
                &tail,
            );

            crate::ops::automation_report::room_left(tx, opening.run_step.id, &came, &kept).expect("recorded");

            let ended = read::automation_run_step(tx.conn(), opening.run_step.id).expect("read").expect("row");
            assert_eq!(ended.exit_id, crate::ops::test_support::way_out(tx, ended.id, crate::model::DONE_EXIT));
            assert_eq!(ended.report, format!("Read {n}, wrote summary.md and score, and 完了 to the way-out file."));
            assert!(ended.output_tail.contains(&format!("\"file_path\":\"{room}/summary.md\"")), "{}", ended.output_tail);
            assert!(ended.output_tail.contains("\"file_path\":\"score\""), "{}", ended.output_tail);
            assert!(!ended.output_tail.contains("out-1.txt") && !ended.output_tail.contains("x9y8z7"), "{}", ended.output_tail);
            let values = read::automation_run_values_of(tx.conn(), ended.id).expect("values");
            let out = |name: &str| {
                let exits: Vec<RunDefExit> = serde_json::from_str(&opening.run_def.exits).expect("exits");
                let id = exits.iter().flat_map(|e| &e.outs).find(|p| p.name == name).expect("port").id;
                values.iter().find(|v| v.direction == AutomationPortDirection::Out && v.port_id == id).cloned()
            };
            assert_eq!(out("score").and_then(|v| v.value).as_deref(), Some("42"));
            let attached = |name: &str| {
                let id = out(name).and_then(|v| v.attachment_id).expect("attached");
                read::attachment(tx.conn(), id).expect("read").expect("row").filename
            };
            assert_eq!(attached("summary").as_deref(), Some("summary.md"), "the name of where it is put back");
            assert_eq!(attached("notes").as_deref(), Some("notes.txt"), "the output's name and its extension");
            let put = std::fs::read_to_string(dir.join("work/docs/out/summary.md")).expect("put back");
            assert_eq!(put, "# まとめ");
            crate::tmpdir::clear_room(std::path::Path::new(&room));
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    /// **A value output calls the files Amenbo named by the names the step declared them under**, the
    /// room's path before them or not, as the report does, and keeps a path the step decided as it is —
    /// even one that holds one of those names; a file output keeps what the agent wrote in it, attached
    /// and put back as it is.
    #[test]
    fn a_clean_room_step_turns_the_names_in_its_room_back_in_its_value_outputs_only() {
        with_tx(|tx| {
            let (opening, dir) = in_its_room_with_outputs(tx, "value-names");
            let room = opening.run_step.room.clone();
            let down = read::automation_run_step(tx.conn(), opening.run_step.id).expect("read").expect("row");
            let note = down.placed_files().into_iter().find(|f| f.name == "note").expect("the input");
            let n = &note.placed_as;
            let value = format!(
                "Read {n}, saved {room}/summary.md and summary.md, wrote {room}/out-1.txt, and 完了 to x9y8z7.txt; old/x9y8z7.txt and myout-1.txt stay."
            );
            let file = format!("Read {n} and saved summary.md and out-1.txt.");
            let (came, kept) = the_agent_wrote(
                &opening,
                &dir,
                &[("summary", "summary.md", Some(file.as_str())), ("score", "out-1.txt", Some(value.as_str()))],
                "",
            );

            crate::ops::automation_report::room_left(tx, opening.run_step.id, &came, &kept).expect("recorded");

            let ended = read::automation_run_step(tx.conn(), opening.run_step.id).expect("read").expect("row");
            assert_eq!(ended.exit_id, crate::ops::test_support::way_out(tx, ended.id, crate::model::DONE_EXIT));
            let values = read::automation_run_values_of(tx.conn(), ended.id).expect("values");
            let out = |name: &str| {
                let exits: Vec<RunDefExit> = serde_json::from_str(&opening.run_def.exits).expect("exits");
                let id = exits.iter().flat_map(|e| &e.outs).find(|p| p.name == name).expect("port").id;
                values.iter().find(|v| v.direction == AutomationPortDirection::Out && v.port_id == id).cloned()
            };
            assert_eq!(
                out("score").and_then(|v| v.value).as_deref(),
                Some(
                    format!(
                        "Read {n}, saved {room}/summary.md and summary.md, wrote score, and 完了 to the way-out file; old/x9y8z7.txt and myout-1.txt stay."
                    )
                    .as_str()
                )
            );
            let id = out("summary").and_then(|v| v.attachment_id).expect("attached");
            let hash = read::attachment(tx.conn(), id).expect("read").expect("row").blob_hash.expect("a blob");
            let attached = crate::blob::BlobStore::at(dir.join("blobs")).read(&hash).expect("bytes");
            assert_eq!(String::from_utf8(attached).expect("utf-8"), file, "attached as the agent wrote it");
            let put = std::fs::read_to_string(dir.join("work/docs/out/summary.md")).expect("put back");
            assert_eq!(put, file, "put back as the agent wrote it");
            crate::tmpdir::clear_room(std::path::Path::new(&room));
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    /// **An output the way out requires that the agent did not write leaves by the error way out**:
    /// nothing is handed on, and nothing is put back.
    #[test]
    fn a_clean_room_step_missing_a_required_output_hands_on_nothing() {
        with_tx(|tx| {
            let (opening, dir) = in_its_room_with_outputs(tx, "missing-out");
            let (came, kept) = the_agent_wrote(
                &opening,
                &dir,
                &[("summary", "s1a2b3.md", Some("# まとめ")), ("score", "v4c5d6.txt", None)],
                "",
            );

            let next = crate::ops::automation_report::room_left(tx, opening.run_step.id, &came, &kept).expect("recorded");

            assert!(matches!(next, crate::ops::automation_report::Next::Halted(_)), "{next:?}");
            let ended = read::automation_run_step(tx.conn(), opening.run_step.id).expect("read").expect("row");
            assert_eq!(ended.exit_id, crate::ops::test_support::way_out(tx, ended.id, ERROR_EXIT));
            assert!(ended.report.contains("\"score\""), "{}", ended.report);
            assert_eq!(failure_said(tx, &ended), said("出力が不正", &ended.report), "nothing the agent wrote is handed on");
            assert!(!dir.join("work/docs/out/summary.md").exists(), "nothing is put back");
            crate::tmpdir::clear_room(std::path::Path::new(&opening.run_step.room));
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    /// **A file output over the per-file limit of an attachment leaves by the error way out**, as a bad
    /// output: it is not put in the blob store, nothing is handed on, and nothing is put back.
    #[test]
    fn a_clean_room_step_with_a_file_output_over_its_limit_hands_on_nothing() {
        with_tx(|tx| {
            let (opening, dir) = in_its_room_with_outputs(tx, "over-limit");
            let limits = crate::blob::CapacityPolicy { document_max: 4, ..crate::blob::CapacityPolicy::default() };
            let (came, kept) = the_agent_wrote_within(
                &opening,
                &dir,
                &[("summary", "s1a2b3.md", Some("# まとめ")), ("score", "v4c5d6.txt", Some("42"))],
                "",
                &limits,
            );
            assert!(matches!(kept.first(), Some(Some(Err(_)))), "not put in the store: {kept:?}");

            let next = crate::ops::automation_report::room_left(tx, opening.run_step.id, &came, &kept).expect("recorded");

            assert!(matches!(next, crate::ops::automation_report::Next::Halted(_)), "{next:?}");
            let ended = read::automation_run_step(tx.conn(), opening.run_step.id).expect("read").expect("row");
            assert_eq!(ended.exit_id, crate::ops::test_support::way_out(tx, ended.id, ERROR_EXIT));
            assert!(ended.report.contains("\"summary\" was not kept"), "{}", ended.report);
            assert_eq!(failure_said(tx, &ended), said("出力が不正", &ended.report), "nothing the agent wrote is handed on");
            assert!(!dir.join("work/docs/out/summary.md").exists(), "nothing is put back");
            crate::tmpdir::clear_room(std::path::Path::new(&opening.run_step.room));
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    /// **A value output larger than a value may hold leaves by the error way out**, as a bad output.
    #[test]
    fn a_clean_room_step_with_a_value_output_too_large_hands_on_nothing() {
        with_tx(|tx| {
            let (opening, dir) = in_its_room_with_outputs(tx, "value-too-large");
            let large = "a".repeat(usize::try_from(crate::ops::automation_room::VALUE_MAX).expect("fits") + 1);
            let (came, kept) = the_agent_wrote(
                &opening,
                &dir,
                &[("summary", "s1a2b3.md", Some("# まとめ")), ("score", "v4c5d6.txt", Some(large.as_str()))],
                "",
            );

            crate::ops::automation_report::room_left(tx, opening.run_step.id, &came, &kept).expect("recorded");

            let ended = read::automation_run_step(tx.conn(), opening.run_step.id).expect("read").expect("row");
            assert_eq!(ended.exit_id, crate::ops::test_support::way_out(tx, ended.id, ERROR_EXIT));
            assert!(ended.report.contains("\"score\" is"), "{}", ended.report);
            assert_eq!(failure_said(tx, &ended), said("出力が不正", &ended.report));
            assert!(!dir.join("work/docs/out/summary.md").exists(), "nothing is put back");
            crate::tmpdir::clear_room(std::path::Path::new(&opening.run_step.room));
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    /// **A way out is named exactly**: only the spaces and line breaks around it are dropped, a name other
    /// than the done one is taken as well, and the error way out never is.
    #[test]
    fn a_way_out_is_named_by_its_exact_name_and_never_the_error_one() {
        use crate::ops::automation_report::exit_named;
        let exits = vec![way_out(1, "完了", vec![]), way_out(2, "差し戻す", vec![]), way_out(3, ERROR_EXIT, vec![])];
        let id = |written: Option<&str>| exit_named(&exits, written).map(|e| e.id);
        assert_eq!(id(None), Ok(1));
        assert_eq!(id(Some("\n差し戻す \n")), Ok(2));
        assert!(id(Some("差し 戻す")).is_err());
        assert_eq!(id(Some("　差し戻す")), Ok(2), "a full-width space is a space too");
        assert!(id(Some("*")).unwrap_err().contains("\"完了\", \"差し戻す\""));
        let without_done = vec![way_out(2, "差し戻す", vec![]), way_out(3, ERROR_EXIT, vec![])];
        assert!(exit_named(&without_done, None).is_err());
    }

    /// The way-out file is read from the room: what it holds, or nothing where the agent wrote none.
    #[test]
    fn a_way_out_file_is_read_from_the_room() {
        let room = amenbo_scratch::scratch("exit-written");
        std::fs::create_dir_all(&room).expect("room");
        assert_eq!(crate::ops::automation_room::exit_written(&room, "x.txt").expect("read"), None);
        std::fs::write(room.join("x.txt"), "完了\n").expect("write");
        assert_eq!(crate::ops::automation_room::exit_written(&room, "x.txt").expect("read").as_deref(), Some("完了\n"));
        std::fs::remove_dir_all(&room).ok();
    }

    fn port(id: i64, name: &str, kind: AutomationPortKind, required: bool) -> RunDefPort {
        RunDefPort { id, name: name.to_string(), kind, required, place_at: None, ext: None, fills: None, room_path: None, rewrites: None }
    }

    fn way_out(id: i64, name: &str, outs: Vec<RunDefPort>) -> RunDefExit {
        RunDefExit { id, name: name.to_string(), outs, then: None, returns_to: None }
    }

    fn room_out(exit_id: i64, port_id: i64, room: &str) -> RoomOut {
        RoomOut { exit_id, port_id, room: room.to_string() }
    }

    #[test]
    fn a_clean_room_step_is_told_what_to_read_how_to_leave_and_where_to_write() {
        let exits = vec![
            way_out(1, "完了", vec![
                port(11, "summary", AutomationPortKind::File, true),
                port(12, "score", AutomationPortKind::Value, false),
            ]),
            way_out(2, "差し戻す", vec![port(21, "reason", AutomationPortKind::File, true)]),
            way_out(3, ERROR_EXIT, vec![port(31, "why", AutomationPortKind::Value, false)]),
        ];
        let names = RoomNames {
            read: vec![RoomFile { name: "brief".to_string(), room: "k7f2q9.md".to_string() }],
            exit: "x3p8m1.txt".to_string(),
            outs: vec![
                room_out(1, 11, "m4h8w1.md"),
                room_out(1, 12, "q2c7v5.txt"),
                room_out(2, 21, "p2d7c5.txt"),
                room_out(3, 31, "z9z9z9.txt"),
            ],
        };
        assert_eq!(
            clean_room_frame(&exits, &[], &names),
            "---\n\
             \n\
             The files below are in the current folder.\n\
             \n\
             Read:\n\
             - brief: k7f2q9.md\n\
             \n\
             Ways out: 完了, 差し戻す. When you finish, write the name of the one you take, and nothing else, to x3p8m1.txt.\n\
             \n\
             Write, for the way out you take (a value is written as the value alone):\n\
             - 完了: summary (file, required) to m4h8w1.md\n\
             - 完了: score (value) to q2c7v5.txt\n\
             - 差し戻す: reason (file, required) to p2d7c5.txt"
        );
    }

    #[test]
    fn a_clean_room_output_that_rewrites_a_file_is_told_its_path_under_read_and_write() {
        let rewriting = |id, name: &str, from| RunDefPort { rewrites: Some(from), ..port(id, name, AutomationPortKind::File, true) };
        let exits = vec![
            way_out(1, "完了", vec![rewriting(11, "draft", crate::model::AutomationRewrite::Input(5))]),
            way_out(2, "差し戻す", vec![rewriting(21, "draft", crate::model::AutomationRewrite::Input(5))]),
        ];
        let names = RoomNames {
            read: vec![
                RoomFile { name: "draft".to_string(), room: "docs/draft.md".to_string() },
                RoomFile { name: "仕様".to_string(), room: "spec.md".to_string() },
            ],
            exit: "exit.txt".to_string(),
            outs: vec![room_out(1, 11, "docs/draft.md"), room_out(2, 21, "docs/draft.md")],
        };
        assert_eq!(
            clean_room_frame(&exits, &[], &names),
            "---\n\
             \n\
             The files below are in the current folder.\n\
             \n\
             Read:\n\
             - draft: docs/draft.md\n\
             - 仕様: spec.md\n\
             \n\
             Ways out: 完了, 差し戻す. When you finish, write the name of the one you take, and nothing else, to exit.txt.\n\
             \n\
             Write, for the way out you take (a value is written as the value alone):\n\
             - 完了: draft (file, required) to docs/draft.md, by editing the file already there in place\n\
             - 差し戻す: draft (file, required) to docs/draft.md, by editing the file already there in place"
        );
    }

    #[test]
    fn a_clean_room_output_whose_source_was_not_put_down_is_told_only_where_to_write() {
        let exits = vec![way_out(1, "完了", vec![RunDefPort {
            rewrites: Some(crate::model::AutomationRewrite::Input(5)),
            ..port(11, "draft", AutomationPortKind::File, false)
        }])];
        let names = RoomNames { exit: "exit.txt".to_string(), outs: vec![room_out(1, 11, "draft.md")], ..RoomNames::default() };
        let frame = clean_room_frame(&exits, &[], &names);
        assert!(!frame.contains("Read:"), "{frame}");
        assert!(frame.ends_with("- 完了: draft (file) to draft.md"), "{frame}");
    }

    #[test]
    fn a_clean_room_step_with_nothing_to_read_or_write_is_told_only_its_ways_out() {
        let exits = vec![way_out(1, "完了", vec![]), way_out(2, "差し戻す", vec![]), way_out(3, ERROR_EXIT, vec![])];
        let names = RoomNames { exit: "x3p8m1.txt".to_string(), ..RoomNames::default() };
        assert_eq!(
            clean_room_frame(&exits, &[], &names),
            "---\n\
             \n\
             The files below are in the current folder.\n\
             \n\
             Ways out: 完了, 差し戻す. When you finish, write the name of the one you take, and nothing else, to x3p8m1.txt."
        );
    }

    #[test]
    fn a_clean_room_output_with_a_closed_set_lists_its_values_under_it() {
        let exits = vec![way_out(1, "完了", vec![port(11, "kind", AutomationPortKind::Value, true)])];
        let names = RoomNames { exit: "x.txt".to_string(), outs: vec![room_out(1, 11, "k.txt")], ..RoomNames::default() };
        let choices: Vec<Choices> = vec![((1, 11), vec!["分類=実装".to_string(), "分類=調査".to_string()])];
        let frame = clean_room_frame(&exits, &choices, &names);
        assert!(
            frame.ends_with(
                "- 完了: kind (value, required) to k.txt\n  \
                 - one `axis=value` a line, one value on each axis you choose on, and only these:\n    \
                 - 分類=実装\n    \
                 - 分類=調査"
            ),
            "{frame}"
        );
    }
}
