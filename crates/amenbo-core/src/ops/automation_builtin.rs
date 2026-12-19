//! **The built-ins** — steps Amenbo carries out itself rather than an agent in a terminal (`AMB-D-964`).
//!
//! Finding a task and reserving it, closing it, cutting a worktree and folding it away are all things
//! the core already does, and does the same way every time. Written into a prompt, each of them costs a
//! terminal, an agent's turns and the chance of a mistyped filter or a task left open. So they are a
//! kind of step: a run opens one where it would open a terminal, carries it out in place
//! ([`carry_out`]), and walks on from the way out it left by, the same road a step's report takes
//! ([`super::automation_report::done`]).
//!
//! **The definition is the code's.** What a built-in does, the settings it reads, the inputs it takes
//! and the ways out it leaves by are written here ([`Builtin`]) and nowhere else. The way out a built-in
//! leaves by is named by the code that runs it, so a name a person could change would be a way out the
//! code never takes.
//!
//! **Its rows are still rows.** The pictures key a way out and a port by the row that declares it
//! (`AMB-D-961`), and a run reads those ids off its version. So a built-in placed on a picture is written out
//! as the rows any step has — from the definition, the first time its action is asked for ([`action`])
//! — and carries its key so that nothing edits them afterwards
//! ([`super::automation`]'s `rewritable`). The library's built-in action is written once per store
//! and found again by its key — but the split by its input, one of which a person makes per list of
//! values and names ([`named_action`], `AMB-D-1234`).
//!
//! **Nobody is chosen to carry one out.** A built-in step names no agent, so the launch check asks no
//! agent of it (`AMB-D-960`) and a placement refuses one for it.
//!
//! **The one that takes a task waits for one** ([`waiting`], `AMB-D-969`, `AMB-D-1130`). A run that
//! comes to it with no task to take ends there, its step never opened, and the launch fills its seat
//! once a task turns up.
//!
//! **What drives git is done before the transaction, not in it** ([`Work::Outside`]). Opening a step is
//! one write transaction, and a fetch from a slow remote held inside it would keep every other writer to
//! the store waiting — the CLI, the GUI and the other runs. So a built-in that works outside the store
//! does its work first ([`work_outside`]), reading the store only to find its way, and the transaction
//! that opens the step writes down what came of it.

use std::borrow::Cow;

use rusqlite::Connection;
use serde::Serialize;

use crate::error::{Error, Result};
use crate::model::{
    AutomationAction, AutomationCfgKind, AutomationOwner, AutomationPictureOwner,
    AutomationPortDirection, AutomationPortKind, AutomationPortOwner, AutomationRun, AutomationRunDef,
    AutomationRunStatus, AutomationRunStep, RunDefCfg, RunDefExit, RunDefIn, RunDefKey, ACTION_BOUNDARY,
    DONE_EXIT, ERROR_EXIT,
};
use crate::ops::automation::{self, EdgeTarget, NewStep};
use crate::ops::automation_builtin_close::CLOSE_TASK;
use crate::ops::automation_builtin_cut::CUT_WORKTREE;
use crate::ops::automation_failure::{Failure, FailureKind};
use crate::ops::automation_builtin_defer::DEFER_TASK;
use crate::ops::automation_builtin_fetch::FETCH;
use crate::ops::automation_builtin_fold::FOLD_WORKTREE;
use crate::ops::automation_builtin_hand_back::HAND_BACK_TASK;
use crate::ops::automation_builtin_make::MAKE_TASK;
use crate::ops::automation_builtin_split::{SPLIT_BY_DIM, SPLIT_BY_VALUE};
use crate::ops::automation_builtin_take::TAKE_TASK;
use crate::ops::automation_builtin_wait::WAIT;
use crate::ops::automation_report::{self, Next, Produced};
use crate::ops::emit_update;
use crate::store_engine::{read, record, WriteTx};
use crate::time::Timestamp;

/// **One built-in, as Amenbo defines it.** Read by the CLI and the GUI to show what one does, and
/// written out as rows wherever one is placed.
#[derive(Serialize)]
pub struct Builtin {
    /// What names it — on a step's row, on the library's action, and on the step a run reads.
    pub key: &'static str,
    /// **Which version of it this build defines** (`AMB-D-1000`). Changing its ways out, their outputs,
    /// its inputs or its settings takes the next number: the library then writes a new action for it
    /// beside the old one, and a placement keeps the version it was placed with. Its code reads the
    /// version a run's step was read from ([`Outside::version`], [`Carry::version`]), so it can still
    /// behave as an older one where that step is older.
    pub version: i64,
    /// The name its step and its library action are written with.
    pub name: &'static str,
    /// What it does, in a sentence a person building with it reads.
    pub does: &'static str,
    /// **What it does, in the order it does it** — a sentence a step, drawn under [`Builtin::does`]
    /// where one is opened, so a reader sees what the run will do there without its code. Words a
    /// reader weighs and nothing the code reads: changing them is not a new [`Builtin::version`].
    pub steps: &'static [&'static str],
    /// **When it leaves by the error way out** — a sentence a cause. With no line from that way out, the
    /// run halts there and calls a person (`AMB-D-966`), so this is when a placed one stops a run. Each
    /// is written from the reason the code gives when it leaves that way (`auto.say.bi.*`), so the two
    /// say the same thing. Like [`Builtin::steps`], not a new version.
    pub halts: &'static [&'static str],
    /// The settings it reads, answered where it is placed.
    pub settings: &'static [BuiltinSetting],
    /// What it takes in.
    pub ins: &'static [BuiltinPort],
    /// The ways out it leaves by, each with what it hands on. The error way out every step carries is
    /// not listed: a built-in that could not finish leaves by it, as any step does.
    pub exits: &'static [BuiltinExit],
    /// Which of two ways out it leaves by, for one whose setting chooses ([`Chooses`]).
    #[serde(skip)]
    pub chooses: Option<Chooses>,
    /// Whether it needs the task a run works to be there before it ([`NeedsTask`]).
    #[serde(skip)]
    pub needs_task: NeedsTask,
    /// The work itself, and where it is done ([`Work`]).
    #[serde(skip)]
    pub work: Work,
}

impl Builtin {
    /// **Whether it can stand only where a role that starts with a task starts** — the built-in that
    /// takes a task. A library offers it nowhere, and the launch check refuses it anywhere else: off a
    /// role's start (`Unmet::TakeTaskOffStart`), and at the start of a role a trigger starts
    /// (`Unmet::RoleStartTakesTask`).
    pub fn starts_a_role_only(&self) -> bool {
        self.key == TAKE_TASK.key
    }
}

/// **Where a built-in's work is done.**
pub enum Work {
    /// Inside the transaction that opens its step ([`Carry`]) — work that reads and writes the store and
    /// nothing else.
    InStore(fn(&Carry<'_, '_>) -> Result<Carried>),
    /// **Before that transaction** ([`Outside`]) — work that drives git, which can take as long as the
    /// remote does. It reads the store to find its way and writes nothing; what it hands back
    /// ([`Worked`]) is written down when the step is opened.
    ///
    /// A built-in of this kind takes no input, never waits and takes no task: those are what the
    /// opening decides after this work is done, so none of them could hold it back.
    Outside(fn(&Outside<'_>) -> Result<Worked>),
    /// Inside that transaction too, but **leaving by a way out the data names** rather than one the code
    /// holds ([`Named`]) — the ways out of the built-in that splits by an axis are that axis's values
    /// (`AMB-D-972`), written onto its action from the axis rather than from [`Builtin::exits`], and
    /// those of the one that splits by its input are the values a person wrote on its action
    /// (`AMB-D-1234`).
    Named(fn(&Carry<'_, '_>) -> Result<Named>),
    /// **Nothing carried out: its step is held open** until the time it reads off what it was handed
    /// and the answers where it was placed ([`Hold`], [`Until`]) — checked as it is opened ([`hold`]),
    /// and ended by the watch once that time has passed ([`time_up`]) — the built-in that waits
    /// (`AMB-D-983`). The step stands under way in the meantime, as an agent's does while it works, so a
    /// pause or a stop acts on it as on any other.
    Holds(fn(&Hold<'_>) -> Result<Until>),
}

/// **What a built-in that holds its step open is handed** ([`Work::Holds`]) — all of it written once
/// and never changed, so the time it comes to is the same whenever it is asked.
pub struct Hold<'a> {
    /// The answers written where the step was placed.
    pub cfg: &'a [RunDefCfg],
    /// What was handed to each of its inputs, by the input's name.
    pub(super) ins: &'a [(String, Option<String>)],
    /// The moment the step was opened.
    pub opened: Timestamp,
    /// The version of the built-in the run's step was read from ([`Builtin::version`]).
    pub version: i64,
}

impl Hold<'_> {
    /// The value handed to one input, where something was.
    pub fn input(&self, name: &str) -> Option<&str> {
        self.ins.iter().find(|(n, _)| n == name).and_then(|(_, v)| v.as_deref())
    }
}

/// **When a held step's time comes**, and how that was set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Until {
    /// The moment the wait ends — already past, for a time handed in that was.
    pub at: Timestamp,
    /// The length of time the settings added up to, where they set it — `None` where an input named
    /// the time.
    pub set_for: Option<chrono::Duration>,
}

/// **How a built-in leaving by a way out the data names finished** — [`Carried`], with a name that is
/// not the code's.
#[derive(Debug)]
pub struct Named {
    pub exit: String,
    pub report: String,
}

/// **What a built-in working outside the store is handed**: the store to read, the run, and the task the
/// stretch under way is about.
pub struct Outside<'a> {
    pub conn: &'a Connection,
    pub run: &'a AutomationRun,
    /// The task the stretch under way is about, or `None` before one is taken.
    pub task_id: Option<i64>,
    /// The answers written where the step was placed.
    pub cfg: &'a [RunDefCfg],
    /// The language the report is written in ([`crate::run_wording::builtin`], `AMB-D-976`) — there is
    /// no transaction to read it off yet.
    pub language: &'a str,
    /// The version of the built-in the run's step was read from ([`Builtin::version`]).
    pub version: i64,
}

/// **How a built-in working outside the store finished** — [`Carried`], with what it hands on through
/// the way out it leaves by, since it had no store to put that down in.
#[derive(Debug)]
pub struct Worked {
    pub exit: &'static str,
    pub report: String,
    /// Each output of that way out it fills, and the value.
    pub hands: Vec<(&'static str, String)>,
}

/// **The work a built-in did outside the store**, done before the transaction that opens its step and
/// handed to it ([`super::automation_step::open`]).
pub struct DoneOutside {
    /// The step it was done for — a result is not written down on another.
    at: RunDefKey,
    worked: Result<Worked>,
}

/// **Do a built-in's work outside the store**, for the step about to be opened — `None` where that
/// step is not a built-in working there, or its run is no longer running and will open nothing.
///
/// A work that went wrong is not an error here: it is handed on, and the step leaves by the error way
/// out, as it would have for a failure inside.
///
/// **The store may move before the step is opened**, since no transaction holds it. Where the run was
/// stopped in between, the opening refuses and what the work did stays done without a record — a
/// worktree cut and not written anywhere, which the next cut for that task is refused on.
/// The version of the built-in a step was read from. A step that names none was written before built-ins
/// had versions, from the first one.
fn version_of(def: &AutomationRunDef) -> i64 {
    def.builtin_version.unwrap_or(1)
}

pub fn work_outside(
    conn: &Connection,
    language: &str,
    run_id: i64,
    at: RunDefKey,
) -> Result<Option<DoneOutside>> {
    let Some(def) = crate::ops::automation_run::def_at(conn, run_id, at)? else {
        return Ok(None);
    };
    let Some(Work::Outside(work)) = def.builtin.as_deref().and_then(find).map(|b| &b.work) else {
        return Ok(None);
    };
    let Some(run) = read::automation_run(conn, run_id)?.filter(|run| run.status == AutomationRunStatus::Running)
    else {
        return Ok(None);
    };
    // The stretch under way, as the opening reads it: a built-in working here takes no task, so it
    // joins that one and opens none.
    let task_id = read::automation_run_task_last(conn, run_id)?.and_then(|s| s.task_id);
    let cfg: Vec<RunDefCfg> = serde_json::from_str(&def.cfg).map_err(Error::from)?;
    let version = version_of(&def);
    let worked = work(&Outside { conn, run: &run, task_id, cfg: &cfg, language, version });
    Ok(Some(DoneOutside { at, worked }))
}

/// A setting a built-in reads.
#[derive(Debug, Serialize)]
pub struct BuiltinSetting {
    pub name: &'static str,
    pub kind: AutomationCfgKind,
    pub required: bool,
    /// The choice list as JSON, for a `choice` alone.
    pub options: Option<&'static str>,
}

/// An input a built-in takes, or an output it hands on.
#[derive(Debug, Serialize)]
pub struct BuiltinPort {
    pub name: &'static str,
    pub kind: AutomationPortKind,
    pub required: bool,
}

/// A way out a built-in leaves by, and what it hands on through it. [`DONE_EXIT`] is the one every
/// owner is born with; any other is declared beside it.
#[derive(Debug, Serialize)]
pub struct BuiltinExit {
    pub name: &'static str,
    pub outs: &'static [BuiltinPort],
}

/// **How the built-in that takes a task waits for one** (`AMB-D-969`, `AMB-D-1130`) — always, where it
/// finds none: there is no way out for nothing to take.
///
/// **Amenbo waits, not the run.** A run that comes to it with nothing for it to act on ends there, its
/// step never opened, and its seat is free again ([`crate::ops::automation_run::end_with_no_task`]); a
/// launch that would come to it so makes no run at all. The app's look asks again every so often and
/// starts a run in the launch's free seat once something has turned up
/// ([`crate::ops::automation_run::top_up`], `AMB-D-1126`). So the time spent waiting leaves no run, no
/// step and no stretch behind it.
///
/// **What is asked is only whether one has turned up** ([`there_to_take`]): it is asked on every look,
/// and a count or a list of every candidate would be asked of every task there is. What it looks for
/// ([`looks_for`]) and what is keeping it waiting ([`held_back`]) are read by the built-in's own module,
/// from the answers where it was placed.
fn waits(key: Option<&str>) -> bool {
    key == Some(TAKE_TASK.key)
}

/// **What keeps the tasks a waiting built-in looks for from being taken** (`AMB-D-999`): the tasks its
/// filter matches that are not started and not ready, counted by what stops them — so a person can
/// read what to close, finish or settle for the run to move again.
///
/// A task stopped by two things is counted under both, and once in [`HeldBack::tasks`]. Each list runs
/// from the one holding the most tasks down.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct HeldBack {
    /// How many tasks are held back.
    pub tasks: usize,
    /// The values ordered before the task's own that are not closed yet.
    pub values: Vec<HeldByValue>,
    /// The unfinished tasks they depend on.
    pub blockers: Vec<HeldByRecord>,
    /// The linked decisions that are not live grounds.
    pub decisions: Vec<HeldByRecord>,
    /// How many are waiting for their start.
    pub not_started: usize,
    /// The first of those starts — a day, or an instant (`AMB-D-1082`). Written as `first_start`, the
    /// reader's day it falls on, and `first_start_at`, the instant when it is one
    /// ([`crate::view::reader_day_wire`]).
    #[serde(flatten, with = "crate::view::reader_day_wire::first_start")]
    pub first_start: Option<crate::model::Schedule>,
    /// How many are still being created.
    pub drafts: usize,
    /// **How many wait for a person's hand** (`AMB-D-1144`, `AMB-D-1155`) — held back by a value still
    /// open before theirs, or a linked decision that is not live grounds. A task held by both is counted
    /// once. One held only by an unfinished task or its start is not counted, for it moves on by itself;
    /// nor is one held only by its creation not being finished, for it is in the hands of whoever is
    /// creating it.
    pub awaits_person: usize,
}

/// One value holding tasks back — by the axis's id, which is where a person goes to close it, and by
/// the words a face shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HeldByValue {
    pub dimension_id: i64,
    pub axis: String,
    pub value: String,
    pub count: usize,
}

/// One task or decision holding tasks back, by its id and its title.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HeldByRecord {
    pub id: i64,
    pub title: String,
    pub count: usize,
}

/// **Which of two ways out a built-in leaves by, as one setting chooses.** Every placement of it leaves
/// by one of the pair and never by the other, so the other is asked of nothing: the launch check asks no
/// line of it, and a task it would hand on through it neither makes the placement an entry nor opens a
/// stretch of the run ([`never_leaves_by`]).
pub struct Chooses {
    /// The setting that chooses, and the choice on it that means [`Chooses::chosen`].
    pub setting: &'static str,
    pub answer: &'static str,
    /// The way out it leaves by where that choice is made.
    pub chosen: &'static str,
    /// The way out it leaves by otherwise — also where the setting is left unanswered.
    pub otherwise: &'static str,
}

/// **Whether a built-in needs the task a run works** — one that halts where the run works no task yet
/// (`AMB-D-1127`). A role whose round starts by a trigger takes no task where it starts, so the launch
/// check refuses its round reaching one of these before a task is taken
/// ([`crate::ops::automation_run::Unmet::NeedsTaskNotTaken`]). Held here, beside the code that halts, so
/// the check reads it rather than a list of keys of its own.
pub enum NeedsTask {
    /// It works with no task — or takes one itself.
    No,
    /// It always works on the run's task.
    Always,
    /// It works on the run's task only where `setting` is answered `answer` where it is placed.
    When { setting: &'static str, answer: &'static str },
}

/// **Whether a placed built-in needs the task a run works**, as it is set there ([`NeedsTask`]). `answer`
/// reads the placement's answer to one setting, as JSON. `false` for a key this build carries none of.
pub fn needs_task<'a>(key: &str, answer: impl Fn(&str) -> Option<&'a str>) -> bool {
    match find(key).map(|b| &b.needs_task) {
        None | Some(NeedsTask::No) => false,
        Some(NeedsTask::Always) => true,
        Some(NeedsTask::When { setting, answer: needs }) => {
            answer(setting).and_then(|value| serde_json::from_str::<String>(value).ok()).as_deref() == Some(*needs)
        }
    }
}

/// The answer written for one setting where the step was placed — JSON, as `automation_cfg.value`
/// holds it — or `None` where nobody answered it.
pub fn answer<'c>(cfg: &'c [RunDefCfg], name: &str) -> Option<&'c str> {
    cfg.iter().find(|c| c.name == name).and_then(|c| c.value.as_deref())
}

/// **Whether this step of a run waits** rather than be opened now: the built-in that takes a task,
/// with no task yet for it to take ([`waits`]). Anything else — an agent's step, a built-in that never
/// waits, a key this build does not know — is opened as it always is.
pub fn waiting(conn: &Connection, run: &AutomationRun, def: &AutomationRunDef) -> Result<bool> {
    let cfg: Vec<RunDefCfg> = serde_json::from_str(&def.cfg).map_err(Error::from)?;
    let roles = crate::ops::automation_run::roles_started(conn, run.id)?;
    waits_now(conn, run.project_id, &roles, def.builtin.as_deref(), &cfg)
}

/// [`waiting`], for the built-in `key` with the answers `cfg` in `project_id`, for a run starting rounds
/// of `roles` — where nothing has been copied onto a run yet, as at a launch.
pub fn waits_now(
    conn: &Connection,
    project_id: i64,
    roles: &[i64],
    key: Option<&str>,
    cfg: &[RunDefCfg],
) -> Result<bool> {
    Ok(there_to_take(conn, project_id, roles, key, cfg)? == Some(false))
}

/// **Whether there is something for the built-in `key` to take now** in `project_id`, for a run
/// starting rounds of `roles`, read from the answers `cfg` where it was placed — `None` for a built-in
/// that has nothing it could wait for. What the watch asks while it waits; a launch starting one more
/// run beside those under way asks since when instead ([`takeable_since`]). One row is read, however
/// many there are.
pub fn there_to_take(
    conn: &Connection,
    project_id: i64,
    roles: &[i64],
    key: Option<&str>,
    cfg: &[RunDefCfg],
) -> Result<Option<bool>> {
    match waits(key) {
        true => Ok(Some(crate::ops::automation_builtin_take::turned_up(conn, project_id, roles, cfg)?)),
        false => Ok(None),
    }
}

/// **Since when there has been something for the built-in `key` to take** in `project_id`, for each of
/// `seats` — a run starting rounds of that role, or of no role in particular for `None` — read from the
/// answers `cfg` where it was placed: what a role waiting for a seat is weighed by (`AMB-D-1145`,
/// [`crate::ops::automation_run::top_up`]). The seats are read in one search, in the order given. `None`
/// for a seat with nothing to take now, and for every seat of a built-in that has nothing it could wait
/// for.
pub fn takeable_since(
    conn: &Connection,
    project_id: i64,
    seats: &[Option<i64>],
    key: Option<&str>,
    cfg: &[RunDefCfg],
) -> Result<Vec<Option<crate::time::Timestamp>>> {
    match waits(key) {
        true => crate::ops::automation_builtin_take::takeable_since(conn, project_id, seats, cfg),
        false => Ok(vec![None; seats.len()]),
    }
}

/// **What the built-in `key` looks for while it waits**, as a person reads it beside the automation —
/// read from the answers where it was placed. What it would find is not listed or counted: that is
/// asked of every task there is. `None` for one that never waits.
pub fn looks_for(key: Option<&str>, cfg: &[RunDefCfg]) -> Option<String> {
    waits(key).then(|| crate::ops::automation_builtin_take::looks_for(cfg))
}

/// **What is keeping the built-in `key` waiting** in `project_id`, for a run starting rounds of `roles`
/// ([`HeldBack`], `AMB-D-999`) — read only when a person is about to look, never by the watch's look,
/// which is the reason [`looks_for`] counts nothing. `None` for one that never waits.
pub fn held_back(
    conn: &Connection,
    project_id: i64,
    roles: &[i64],
    key: Option<&str>,
    cfg: &[RunDefCfg],
) -> Result<Option<HeldBack>> {
    match waits(key) {
        true => Ok(crate::ops::automation_builtin_take::held_back(conn, project_id, &[roles], cfg)?.pop()),
        false => Ok(None),
    }
}

/// **The way out a placed built-in never leaves by**, as it is set there — the launch check asks no
/// line of it. `answer` reads the placement's answer to one setting.
pub fn never_leaves_by<'a>(key: &str, answer: impl Fn(&str) -> Option<&'a str>) -> Option<&'static str> {
    let chooses = find(key)?.chooses.as_ref()?;
    let chosen = answer(chooses.setting).and_then(|value| serde_json::from_str::<String>(value).ok());
    Some(match chosen.as_deref() == Some(chooses.answer) {
        true => chooses.otherwise,
        false => chooses.chosen,
    })
}

/// [`never_leaves_by`], for a step as a run reads it, read from the answers written with it. `None` for an
/// agent's step.
pub fn never_leaves_by_def(def: &AutomationRunDef) -> Result<Option<&'static str>> {
    let Some(key) = def.builtin.as_deref() else {
        return Ok(None);
    };
    let cfg: Vec<RunDefCfg> = serde_json::from_str(&def.cfg).map_err(Error::from)?;
    Ok(never_leaves_by(key, |setting| answer(&cfg, setting)))
}

/// **What a built-in is handed while it runs**: the store, the run and the execution it is carried
/// out under, the task the stretch is about, and the answers it reads.
pub struct Carry<'a, 't> {
    pub tx: &'a WriteTx<'t>,
    pub run: &'a AutomationRun,
    pub run_step: &'a AutomationRunStep,
    /// The task the stretch under way is about, or `None` before one is taken.
    pub task_id: Option<i64>,
    pub exits: &'a [RunDefExit],
    ins: &'a [(String, Option<String>)],
    cfg: &'a [RunDefCfg],
    /// The version of the built-in the run's step was read from ([`Builtin::version`]).
    pub version: i64,
}

impl Carry<'_, '_> {
    /// The value handed to one input, where something was.
    pub fn input(&self, name: &str) -> Option<&str> {
        self.ins.iter().find(|(n, _)| n == name).and_then(|(_, v)| v.as_deref())
    }

    /// The answer written for one setting where the step was placed — JSON, as `automation_cfg.value`
    /// holds it — or `None` where nobody answered it.
    pub fn setting(&self, name: &str) -> Option<&str> {
        answer(self.cfg, name)
    }

    /// **Put down one thing this built-in hands on**, on the output of that name on the way out it is
    /// about to leave by — the door an agent's step puts it down through ([`automation_report::out`]).
    pub fn put(&self, exit: &str, port: &str, produced: Produced<'_>) -> Result<()> {
        let declared = self
            .exits
            .iter()
            .find(|e| e.name == exit)
            .and_then(|e| e.outs.iter().find(|p| p.name == port))
            .ok_or_else(|| {
                Error::invalid(format!("the built-in hands on no '{port}' through that way out"))
            })?;
        automation_report::out(self.tx, self.run_step.id, declared.id, produced)?;
        Ok(())
    }
}

/// **How a built-in finished**: the way out it leaves by, and the report the run keeps of it.
#[derive(Debug)]
pub struct Carried {
    pub exit: &'static str,
    pub report: String,
}

/// **Every built-in this build carries.** Each is its own module, holding its definition and the work
/// it does.
#[cfg(not(test))]
const BUILTINS: &[Builtin] = &[
    TAKE_TASK,
    MAKE_TASK,
    CUT_WORKTREE,
    FOLD_WORKTREE,
    CLOSE_TASK,
    HAND_BACK_TASK,
    DEFER_TASK,
    FETCH,
    SPLIT_BY_DIM,
    SPLIT_BY_VALUE,
    WAIT,
];
#[cfg(test)]
const BUILTINS: &[Builtin] = &[
    TAKE_TASK,
    MAKE_TASK,
    CUT_WORKTREE,
    FOLD_WORKTREE,
    CLOSE_TASK,
    HAND_BACK_TASK,
    DEFER_TASK,
    FETCH,
    SPLIT_BY_DIM,
    SPLIT_BY_VALUE,
    WAIT,
    tests::STAMP,
    tests::FALLS,
];

/// Every built-in, in the order a library lists them.
pub fn all() -> &'static [Builtin] {
    BUILTINS
}

/// The built-in of this key, or `None` where this build carries none.
pub fn find(key: &str) -> Option<&'static Builtin> {
    BUILTINS.iter().find(|b| b.key == key)
}

/// The built-in of this key, or a refusal naming the ones there are.
fn known(key: &str) -> Result<&'static Builtin> {
    find(key).ok_or_else(|| {
        let there = BUILTINS.iter().map(|b| b.key).collect::<Vec<_>>();
        Error::not_found(match there.is_empty() {
            true => format!("Amenbo has no built-in '{key}' — this build carries none yet"),
            false => format!("Amenbo has no built-in '{key}' — the ones it has: {}", there.join(", ")),
        })
    })
}

// ───────────────────────── written out as rows ─────────────────────────

/// **The one step of a built-in's library action**, written from its definition: its ways out and
/// ports, and the settings it reads declared on the action it stands in. That action is the only place
/// a built-in is a step (`AMB-D-969`): nobody puts one inside an action they wrote.
fn step_of(tx: &WriteTx<'_>, action_id: i64, builtin: &Builtin) -> Result<crate::model::AutomationStep> {
    for setting in builtin.settings {
        automation::cfg_add(tx, action_id, setting.name, setting.kind, setting.required, setting.options)?;
    }
    let step = automation::step_add(tx, action_id, NewStep::new(builtin.name, ""))?;
    unborn_unless_declared(tx, builtin, AutomationOwner::Step, step.id)?;
    for exit in builtin.exits {
        if exit.name != DONE_EXIT {
            automation::exit_add(tx, AutomationOwner::Step, step.id, Some(exit.name))?;
        }
        let owner =
            read::automation_exit_by_name(tx.conn(), AutomationOwner::Step, step.id, Some(exit.name))?
            .ok_or_else(|| Error::invalid("the way out was not written"))?;
        for out in exit.outs {
            automation::declare_port(
                tx,
                AutomationPortOwner::Exit,
                owner.id,
                AutomationPortDirection::Out,
                out.name,
                out.kind,
                out.required,
            )?;
        }
    }
    for input in builtin.ins {
        automation::port_add(
            tx,
            AutomationPortOwner::Step,
            step.id,
            AutomationPortDirection::In,
            input.name,
            input.kind,
            input.required,
        )?;
    }
    // Last, so every write above got past the guard that refuses a built-in's rows.
    let mut marked = step.clone();
    marked.builtin = Some(builtin.key.to_string());
    marked.updated_at = Timestamp::now();
    emit_update(tx, record::automation_action_step(&step), record::automation_action_step(&marked))?;
    Ok(marked)
}

/// **The library's action for a built-in**, written the first time it is asked for and found by its key
/// and this build's version after that (`AMB-D-1000`). One written from an older version stays for the
/// placements that point at it. It is the device's (`project_id` `None`), so every project's automations reach it.
///
/// It is the built-in as one step, joined to the action's edge the way a whole action written from one
/// prompt is ([`automation::action_from_prompt`]): each way out of the step returns by the action's way
/// out of the same name, what it hands on is carried out through it, and each input the action takes is
/// wired in.
pub fn action(tx: &WriteTx<'_>, key: &str) -> Result<AutomationAction> {
    let builtin = known(key)?;
    if builtin.key == SPLIT_BY_DIM.key {
        return Err(Error::invalid(format!(
            "the built-in '{key}' splits by an axis, and there is one of it per axis — name the axis"
        )));
    }
    if builtin.key == SPLIT_BY_VALUE.key {
        return Err(Error::invalid(format!(
            "the built-in '{key}' leaves by ways out a person writes, so there is one of it per list of \
             values in a project's library — make one with `automation action-add --builtin {key}`, give it \
             its ways out, save it and place that action"
        )));
    }
    if let Some(written) = read::automation_action_builtin(tx.conn(), key, builtin.version)? {
        return Ok(written);
    }
    write_action(tx, builtin, None, None)
}

/// **The library action for a built-in, on an axis where it splits by one** — [`action`] for any other,
/// and for the built-in that splits by an axis, the one written for that axis
/// ([`crate::ops::automation_builtin_split::action`]). An axis named for any other is refused rather
/// than dropped.
pub fn action_on(tx: &WriteTx<'_>, key: &str, axis: Option<i64>) -> Result<AutomationAction> {
    match (key == SPLIT_BY_DIM.key, axis) {
        (true, Some(axis)) => crate::ops::automation_builtin_split::action(tx, axis),
        (false, Some(_)) => Err(Error::invalid(format!(
            "the built-in '{key}' does not split by an axis, so it takes none"
        ))),
        (_, None) => action(tx, key),
    }
}

/// **Whether an action's record is its one version** (`AMB-D-1000`) — a built-in, whose `action_id` names
/// the version of it a placement stands on. Not the split by its input: a person writes its ways out and
/// saves them as versions, as on an action they wrote (`AMB-D-1234`).
pub fn record_is_version(action: &AutomationAction) -> bool {
    action.builtin.as_deref().is_some_and(|key| key != SPLIT_BY_VALUE.key)
}

/// **A library action of a built-in, in `project_id`'s library and called `name`** — for the built-in
/// there is one of per list of values a person writes ([`SPLIT_BY_VALUE`],
/// [`crate::ops::automation_builtin_split::value_action`]). Any other is refused: it has one action Amenbo
/// writes, found by its key where it is placed.
pub fn named_action(tx: &WriteTx<'_>, key: &str, project_id: i64, name: &str) -> Result<AutomationAction> {
    let builtin = known(key)?;
    if builtin.key != SPLIT_BY_VALUE.key {
        return Err(Error::invalid(format!(
            "the built-in '{key}' is not made in a library by name — place it with `automation place-add \
             --builtin {key}`"
        )));
    }
    crate::ops::automation_builtin_split::value_action(tx, project_id, name)
}

/// **Write a built-in's library action** from its definition — in the device's library, or in the
/// project's where it splits by that project's axis (`AMB-D-972`), marked with the axis too.
pub(crate) fn write_action(
    tx: &WriteTx<'_>,
    builtin: &Builtin,
    project_id: Option<i64>,
    axis: Option<i64>,
) -> Result<AutomationAction> {
    let action = automation::action_add(tx, project_id, builtin.name, builtin.does)?;
    unborn_unless_declared(tx, builtin, AutomationOwner::Action, action.id)?;
    let step = step_of(tx, action.id, builtin)?;
    for exit in builtin.exits {
        if exit.name != DONE_EXIT {
            automation::exit_add(tx, AutomationOwner::Action, action.id, Some(exit.name))?;
        }
        let owner =
            read::automation_exit_by_name(tx.conn(), AutomationOwner::Action, action.id, Some(exit.name))?
                .ok_or_else(|| Error::invalid("the way out was not written"))?;
        for out in exit.outs {
            automation::declare_port(
                tx,
                AutomationPortOwner::Exit,
                owner.id,
                AutomationPortDirection::Out,
                out.name,
                out.kind,
                out.required,
            )?;
        }
    }
    let every_exit = builtin.exits.iter().map(|e| e.name).chain([ERROR_EXIT]);
    for name in every_exit {
        automation::edge_add(
            tx,
            AutomationPictureOwner::Action,
            step.id,
            Some(name),
            EdgeTarget::Exit(Some(name.to_string())),
            None,
        )?;
    }
    for exit in builtin.exits {
        for out in exit.outs {
            automation::wire_add(
                tx,
                AutomationPictureOwner::Action,
                step.id,
                Some(exit.name),
                out.name,
                ACTION_BOUNDARY,
                out.name,
            )?;
        }
    }
    for input in builtin.ins {
        automation::port_add(
            tx,
            AutomationPortOwner::Action,
            action.id,
            AutomationPortDirection::In,
            input.name,
            input.kind,
            input.required,
        )?;
        automation::wire_add(
            tx,
            AutomationPictureOwner::Action,
            ACTION_BOUNDARY,
            None,
            input.name,
            step.id,
            input.name,
        )?;
    }
    let entered = automation::action_set_entry(tx, action.id, Some(step.id))?;
    let mut marked = entered.clone();
    marked.builtin = Some(builtin.key.to_string());
    marked.builtin_dimension_id = axis;
    marked.builtin_version = Some(builtin.version);
    marked.updated_at = Timestamp::now();
    emit_update(tx, record::automation_action(&entered), record::automation_action(&marked))?;
    Ok(marked)
}

/// **Every owner is born with [`DONE_EXIT`]; a built-in keeps it only where it leaves by it.** Left
/// standing with nothing after it, it would be a way out the launch check asks a line for and the code
/// never takes.
fn unborn_unless_declared(
    tx: &WriteTx<'_>,
    builtin: &Builtin,
    owner: AutomationOwner,
    owner_id: i64,
) -> Result<()> {
    if builtin.exits.iter().any(|e| e.name == DONE_EXIT) {
        return Ok(());
    }
    if let Some(done) = read::automation_exit_by_name(tx.conn(), owner, owner_id, Some(DONE_EXIT))? {
        automation::exit_delete(tx, done.id)?;
    }
    Ok(())
}

// ───────────────────────── carried out ─────────────────────────

/// **Carry a built-in step out**, where [`super::automation_step::open`] would have opened a terminal on
/// it, and report it done the way an agent's step reports — so what the run does next is read off the
/// same way out, by the same door.
///
/// **A built-in that could not finish leaves by the error way out**, with what went wrong as its report,
/// and the picture decides what follows (left alone, a person is called). So does a step whose key this
/// build does not know — a store carried back to an older Amenbo — and a way out the code named that
/// the step does not declare.
///
/// **A built-in working outside the store is not worked here** ([`Work::Outside`]): what it did is
/// `outside`, done before this transaction, and only written down. Handed nothing, it leaves by the
/// error way out rather than drive git with every other writer waiting.
#[allow(clippy::too_many_arguments)]
pub(crate) fn carry_out(
    tx: &WriteTx<'_>,
    run: &AutomationRun,
    run_step: &AutomationRunStep,
    def: &AutomationRunDef,
    exits: &[RunDefExit],
    ins: &[(String, Option<String>)],
    task_id: Option<i64>,
    outside: Option<DoneOutside>,
) -> Result<Next> {
    let cfg: Vec<RunDefCfg> = serde_json::from_str(&def.cfg).map_err(Error::from)?;
    let key = def.builtin.as_deref().unwrap_or_default();
    let say = |what: &str| crate::run_wording::builtin(tx.language(), what, &[("builtin", key)]);
    let carried = known(key).and_then(|builtin| {
        let carry = Carry { tx, run, run_step, task_id, exits, ins, cfg: &cfg, version: version_of(def) };
        match &builtin.work {
            Work::InStore(work) => work(&carry).map(|c| (Cow::Borrowed(c.exit), c.report)),
            Work::Named(work) => work(&carry).map(|n| (Cow::Owned(n.exit), n.report)),
            Work::Outside(_) => match outside.filter(|done| done.at == def.key()) {
                Some(done) => done.worked.and_then(|worked| {
                    for (port, value) in &worked.hands {
                        carry.put(worked.exit, port, Produced::Value(value))?;
                    }
                    Ok((Cow::Borrowed(worked.exit), worked.report))
                }),
                None => Err(Error::invalid(say("outsideNotDone"))),
            },
            Work::Holds(_) => Err(Error::invalid(say("holdsNotCarried"))),
        }
    });
    let (exit, report) = match carried {
        Ok(carried) => carried,
        // Worded for the reader: a refusal from another operation is said from the screen's template for
        // its code, and one of the built-in's own already is (`AMB-D-976`).
        Err(e) => (Cow::Borrowed(ERROR_EXIT), crate::run_wording::error(tx.language(), &e)),
    };
    let leaves_by = |name: &str| exits.iter().find(|e| e.name == name).map(|e| e.id);
    let Some(exit_id) = leaves_by(&exit) else {
        return fell_over(tx, run_step, exits, &say("undeclaredExit"));
    };
    // A built-in that fell over hands on how (`AMB-D-1234`): what went wrong is the report it leaves with.
    if exit == ERROR_EXIT {
        automation_report::failed(tx, run_step, exits, &Failure::new(FailureKind::Other, report.as_str()))?;
    }
    match automation_report::done(tx, run_step.id, Some(exit_id), &report) {
        Ok(next) => Ok(next),
        // What the code named would not finish the step — a required output it did not put down, or a
        // report it owed. That is the built-in falling over, and it is said as such.
        Err(e) if exit != ERROR_EXIT => fell_over(tx, run_step, exits, &crate::run_wording::error(tx.language(), &e)),
        Err(e) => Err(e),
    }
}

// ───────────────────────── held open ─────────────────────────

/// **How opening a built-in that holds its step went** ([`Work::Holds`]).
pub(crate) enum Held {
    /// The step stands under way until its time has passed.
    Holding,
    /// What it was set to could not be waited on, so it left by the error way out, and this is what
    /// that way out leads to.
    FellOver(Box<Next>),
}

/// When this step's time comes, or `None` for one that is not held ([`Work::Holds`]). What it was handed
/// is read off the values written under its inputs as it was opened, and keyed by the name of the input
/// each filled.
fn holds_for(
    conn: &Connection,
    run_step: &AutomationRunStep,
    def: &AutomationRunDef,
) -> Option<Result<Until>> {
    let Work::Holds(until) = def.builtin.as_deref().and_then(find)?.work else {
        return None;
    };
    let reading = || -> Result<Until> {
        let cfg: Vec<RunDefCfg> = serde_json::from_str(&def.cfg).map_err(Error::from)?;
        let ports: Vec<RunDefIn> = serde_json::from_str(&def.ins).map_err(Error::from)?;
        let ins: Vec<(String, Option<String>)> = read::automation_run_values_of(conn, run_step.id)?
            .into_iter()
            .filter(|v| v.direction == AutomationPortDirection::In)
            .filter_map(|v| {
                let port = ports.iter().find(|p| p.port.id == v.port_id)?;
                Some((port.port.name.clone(), v.value))
            })
            .collect();
        let opened = run_step.started_at.unwrap_or(run_step.created_at);
        until(&Hold { cfg: &cfg, ins: &ins, opened, version: version_of(def) })
    };
    Some(reading())
}

/// **Hold a built-in's step open** where [`carry_out`] would carry it out — `None` for a step that is not
/// held. Nothing is written: the execution already stands under way, and when it ends is read off it
/// ([`held_until`]). Answers or an input that say no time to wait for leave by the error way out at once,
/// saying why. The values handed to its inputs are written before this, so they are read here.
pub(crate) fn hold(
    tx: &WriteTx<'_>,
    run_step: &AutomationRunStep,
    def: &AutomationRunDef,
    exits: &[RunDefExit],
) -> Result<Option<Held>> {
    match holds_for(tx.conn(), run_step, def) {
        None => Ok(None),
        Some(Ok(_)) => Ok(Some(Held::Holding)),
        Some(Err(e)) => {
            let why = crate::run_wording::error(tx.language(), &e);
            Ok(Some(Held::FellOver(Box::new(fell_over(tx, run_step, exits, &why)?))))
        }
    }
}

/// **When a held step's time comes** — the time handed to it, or the moment it was opened plus how long
/// the answers where it was placed say. All of them are written once and never change, so the watch
/// reads it once a step and keeps it ([`standing`]). A time already past is due on the next look. `None`
/// for a step that is not held.
pub fn held_until(conn: &Connection, run_step: &AutomationRunStep) -> Result<Option<Timestamp>> {
    let Some(def) = crate::ops::automation_run::def_of(conn, run_step)? else {
        return Ok(None);
    };
    let Some(until) = holds_for(conn, run_step, &def) else {
        return Ok(None);
    };
    Ok(Some(until?.at))
}

/// **The held step this run is waiting in**, with when its time comes — its last step, still under way,
/// and held — or `None`. Only a run still running is asked about: a run that is over closed its held
/// step as it ended, and a stop is the end of the wait. A held step whose time cannot be read counts as
/// none: it left by the error way out as it was opened, so it is not one a run stands on.
///
/// What a run waiting here is doing is read off the store, not a process, so it outlives the app: the
/// startup's sweep leaves it running ([`super::automation_stop::sweep`]), and the first look after it
/// ends the wait where the time has come ([`due`]).
pub fn waiting_in(conn: &Connection, run_id: i64) -> Result<Option<(i64, Timestamp)>> {
    let Some(last) = under_way(conn, run_id)? else {
        return Ok(None);
    };
    Ok(match held_until(conn, &last) {
        Ok(Some(until)) => Some((last.id, until)),
        _ => None,
    })
}

/// **The step this run stands on while it is under way** — the last step of a running run, still
/// `running` — or `None`: a run between two steps or not running has none. Two small reads and no
/// definition, so the watch can ask it of every run on every look.
pub fn under_way(conn: &Connection, run_id: i64) -> Result<Option<AutomationRunStep>> {
    let running = read::automation_run(conn, run_id)?.is_some_and(|run| run.status == AutomationRunStatus::Running);
    if !running {
        return Ok(None);
    }
    let Some(last) = read::automation_run_steps_of(conn, run_id)?.pop() else {
        return Ok(None);
    };
    Ok((last.status == crate::model::AutomationRunStepStatus::Running).then_some(last))
}

/// **What a step under way is, as the watch acts on it** ([`standing`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Standing {
    /// When its time comes, where it is a held step ([`held_until`]) — `None` for any other, and for a
    /// held step whose time cannot be read, as [`waiting_in`] counts it.
    pub held_until: Option<Timestamp>,
    /// Whether it is a script step — the watch then records what the program came to where the thread
    /// that waited for it is gone (`AMB-D-1237`, [`crate::ops::automation_report::script_lost`]).
    pub script: bool,
}

/// **What a step under way is**: a held step and until when, a script step, or neither — read off the
/// step it ran, looked up once ([`crate::ops::automation_run::def_of`]). A step whose definition cannot
/// be read any more is neither.
///
/// **It does not change while the step stands.** The step it ran is named on the execution, and when a
/// held step ends is read off what was written as it opened ([`held_until`]), so the watch reads this
/// once a step and keeps it rather than looking the definition up every look (`AMB-D-1282`).
pub fn standing(conn: &Connection, run_step: &AutomationRunStep) -> Result<Standing> {
    let Some(def) = crate::ops::automation_run::def_of(conn, run_step)? else {
        return Ok(Standing { held_until: None, script: false });
    };
    let held_until = match holds_for(conn, run_step, &def) {
        Some(Ok(until)) => Some(until.at),
        _ => None,
    };
    Ok(Standing { held_until, script: def.script.is_some() })
}

/// **The held step of this run whose time has come by `now`**, or `None` ([`waiting_in`]) — what
/// [`time_up`] asks before it ends one. The thread that keeps runs going answers it from what it kept
/// of the step ([`standing`]) rather than asking it every look.
pub fn due(conn: &Connection, run_id: i64, now: Timestamp) -> Result<Option<i64>> {
    Ok(waiting_in(conn, run_id)?.filter(|(_, until)| until.0 <= now.0).map(|(id, _)| id))
}

/// **End a held step whose time has come**: it leaves by [`DONE_EXIT`] with how long it waited — and from
/// the second version on, until when — as its report, and the run walks on from there as after an
/// agent's report — a pause asked for meanwhile takes hold here. A step that is not held, or whose time
/// has not come ([`due`]), is refused.
pub fn time_up(tx: &WriteTx<'_>, run_step_id: i64) -> Result<Next> {
    time_up_at(tx, run_step_id, Timestamp::now())
}

pub(crate) fn time_up_at(tx: &WriteTx<'_>, run_step_id: i64, now: Timestamp) -> Result<Next> {
    let run_step = read::automation_run_step(tx.conn(), run_step_id)?
        .ok_or_else(|| Error::not_found(format!("step execution '{run_step_id}' not found")))?;
    if due(tx.conn(), run_step.run_id, now)? != Some(run_step_id) {
        return Err(Error::invalid(format!(
            "step execution '{run_step_id}' is not a wait whose time has come"
        )));
    }
    let def = crate::ops::automation_run::def_of(tx.conn(), &run_step)?
        .ok_or_else(|| Error::not_found(format!("the step execution '{run_step_id}' ran is not found")))?;
    let until = holds_for(tx.conn(), &run_step, &def).ok_or_else(|| Error::invalid("the step is not held"))??;
    let exits: Vec<RunDefExit> = serde_json::from_str(&def.exits).map_err(Error::from)?;
    let done = exits
        .iter()
        .find(|e| e.name == DONE_EXIT)
        .ok_or_else(|| Error::invalid("the step carries no done way out"))?;
    let report = waited(tx.language(), version_of(&def), until);
    automation_report::done(tx, run_step_id, Some(done.id), &report)
}

/// **The report a held step leaves with** — how long it waited, as it was set; from the second version
/// on, until when as well (`waitedFor`), or that alone where an input named the time (`waitedUntil`).
/// The first version's report stays as it was.
fn waited(language: &str, version: i64, until: Until) -> String {
    let at = until.at.to_rfc3339_z();
    let Some(how_long) = until.set_for else {
        return crate::run_wording::builtin(language, "waitedUntil", &[("until", &at)]);
    };
    let s = how_long.num_seconds();
    let [hours, minutes, seconds] = [s / 3600, s % 3600 / 60, s % 60].map(|n| n.to_string());
    let length = [("hours", hours.as_str()), ("minutes", minutes.as_str()), ("seconds", seconds.as_str())];
    match version {
        1 => crate::run_wording::builtin(language, "waited", &length),
        _ => {
            let slots = [length.as_slice(), &[("until", at.as_str())]].concat();
            crate::run_wording::builtin(language, "waitedFor", &slots)
        }
    }
}

/// Leave by the error way out, saying why — and handing that on as how the built-in fell over
/// (`AMB-D-1234`).
fn fell_over(
    tx: &WriteTx<'_>,
    run_step: &AutomationRunStep,
    exits: &[RunDefExit],
    why: &str,
) -> Result<Next> {
    let error = exits
        .iter()
        .find(|e| e.name == ERROR_EXIT)
        .ok_or_else(|| Error::invalid("the step carries no error way out"))?;
    automation_report::failed(tx, run_step, exits, &Failure::new(FailureKind::Other, why))?;
    automation_report::done(tx, run_step.id, Some(error.id), why)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A built-in that puts down the value it was handed, stamped — and leaves by "stamped".
    pub(super) const STAMP: Builtin = Builtin {
        key: "test_stamp",
        version: 1,
        name: "Stamp",
        does: "hands on what it was given, stamped",
        steps: &["reads the note", "hands it on, stamped"],
        halts: &[],
        settings: &[BuiltinSetting {
            name: "stamp",
            kind: AutomationCfgKind::Text,
            required: false,
            options: None,
        }],
        ins: &[BuiltinPort { name: "note", kind: AutomationPortKind::Value, required: false }],
        exits: &[
            BuiltinExit {
                name: "stamped",
                outs: &[BuiltinPort { name: "stamped", kind: AutomationPortKind::Value, required: true }],
            },
            BuiltinExit { name: DONE_EXIT, outs: &[] },
        ],
        chooses: None,
        needs_task: NeedsTask::No,
        work: Work::InStore(|carry| {
            let stamp = carry.setting("stamp").unwrap_or("\"ok\"");
            let note = carry.input("note").unwrap_or("nothing");
            let stamped = format!("{note} {stamp}");
            carry.put("stamped", "stamped", Produced::Value(&stamped))?;
            Ok(Carried { exit: "stamped", report: format!("stamped {note}") })
        }),
    };

    /// A built-in that falls over every time.
    pub(super) const FALLS: Builtin = Builtin {
        key: "test_falls",
        version: 1,
        name: "Falls",
        does: "never finishes",
        steps: &[],
        halts: &["always"],
        settings: &[],
        ins: &[],
        exits: &[BuiltinExit { name: DONE_EXIT, outs: &[] }],
        chooses: None,
        needs_task: NeedsTask::No,
        work: Work::InStore(|_| Err(Error::invalid("the floor gave way"))),
    };

    use crate::model::{ActorKind, Automation, AutomationPlacement, AutomationRunStatus, AutomationStep};
    use crate::ops::automation::NewAutomation;
    use crate::ops::automation_run::{check, launch_past_the_task_checks as launch, nothing_asked, Launcher, Unmet};
    use crate::ops::automation_step::Opened;
    use crate::ops::test_support::open;
    use crate::ops::test_support::{mk_out, mk_placed, mk_project, mk_task_in, with_tx};

    /// An agent's step that takes a task and hands on a note through "found", followed by the built-in
    /// `key` placed on its own, fed the note. Every way out of both is decided.
    struct Picture {
        automation: Automation,
        project: i64,
        first: AutomationPlacement,
        builtin: AutomationPlacement,
    }

    fn picture(tx: &WriteTx<'_>, key: &str) -> Picture {
        let project = mk_project(tx, "amenbo");
        let automation =
            automation::add(tx, project, NewAutomation { name: "loop".into(), failures_to: Some(crate::model::FailuresTo::Human), ..Default::default() })
                .expect("automation");
        let (first_action, first) = mk_placed(tx, &automation, "Take", "take one", "claude");
        crate::ops::test_support::mk_exit(tx, &first_action, "found");
        mk_out(tx, &first_action, Some("found"), "task", AutomationPortKind::TaskTake, true);
        mk_out(tx, &first_action, Some("found"), "note", AutomationPortKind::Value, true);
        let builtin_action = action(tx, key).expect("the built-in's action");
        let builtin = automation::placement_add(tx, automation.id, builtin_action.id).expect("place it");
        let on = AutomationPictureOwner::Automation;
        if find(key).expect("known").ins.iter().any(|i| i.name == "note") {
            automation::wire_add(tx, on, first.id, Some("found"), "note", builtin.id, "note").expect("wire");
        }
        automation::edge_add(tx, on, first.id, Some("found"), EdgeTarget::Go(builtin.id), None).expect("on");
        automation::edge_add(tx, on, first.id, None, EdgeTarget::Done, None).expect("closes");
        for exit in find(key).expect("known").exits {
            automation::edge_add(tx, on, builtin.id, Some(exit.name), EdgeTarget::Done, None).expect("closes");
        }
        crate::ops::test_support::start_at(tx, automation.id, first.id);
        Picture { automation, project, first, builtin }
    }

    fn launched(tx: &WriteTx<'_>, automation: &Automation) -> AutomationRun {
        let startable = vec!["claude".to_string()];
        let by = Launcher {
            default_agent: None,
            startable: Some(&startable),
            models: nothing_asked(),
            workspace_open: Some(true),
            by: Some(ActorKind::Ai),
        };
        launch(tx, automation.id, &by).expect("launch")
    }

    fn def_of(tx: &WriteTx<'_>, run: &AutomationRun, placement: &AutomationPlacement) -> AutomationRunDef {
        crate::ops::automation_run::current_defs(tx.conn(), run.id)
            .expect("defs")
            .into_iter()
            .find(|d| d.placement_id == Some(placement.id))
            .expect("the spot's copy")
    }

    /// Walk the first step: take a task, hand on the note, leave by "found". What comes back is the
    /// step the run opens next.
    fn past_the_first(tx: &WriteTx<'_>, p: &Picture, run: &AutomationRun) -> AutomationRunDef {
        let startable = vec!["claude".to_string()];
        let opening = match open(tx, run.id, def_of(tx, run, &p.first).key(), Some(&startable)).expect("open") {
            Opened::Ready(opening) => *opening,
            other => panic!("the agent's step opens a terminal, not {other:?}"),
        };
        let task = mk_task_in(tx, "one", Some(p.project));
        automation_report::take(tx, opening.run_step.id, task).expect("take");
        let note = crate::ops::test_support::out_port(tx, opening.run_step.id, None, "note");
        automation_report::out(tx, opening.run_step.id, note, Produced::Value("hello")).expect("note");
        let found = crate::ops::test_support::way_out(tx, opening.run_step.id, "found");
        match automation_report::done(tx, opening.run_step.id, found, "took one").expect("done") {
            Next::Step(def) => *def,
            other => panic!("the run goes on to the built-in, not {other:?}"),
        }
    }

    /// **A built-in working outside the store takes no input, never waits and takes no task** — the
    /// opening decides those after its work is done, so none of them may hold that work back.
    #[test]
    fn a_built_in_working_outside_is_held_back_by_nothing_the_opening_decides() {
        for builtin in all().iter().filter(|b| matches!(b.work, Work::Outside(_))) {
            assert!(builtin.ins.is_empty(), "{} takes an input", builtin.key);
            assert_ne!(builtin.key, TAKE_TASK.key, "{} waits for a task", builtin.key);
            let takes = builtin.exits.iter().flat_map(|e| e.outs).any(|p| p.kind == AutomationPortKind::TaskTake);
            assert!(!takes, "{} takes a task", builtin.key);
        }
    }

    /// **Only the built-in that takes a task is kept to where a role starts** — every other one a
    /// library offers wherever a step can go.
    #[test]
    fn only_taking_a_task_is_kept_to_where_a_role_starts() {
        let kept: Vec<&str> = all().iter().filter(|b| b.starts_a_role_only()).map(|b| b.key).collect();
        assert_eq!(kept, vec![TAKE_TASK.key]);
    }

    /// **A built-in's action is written once, from the definition, and found again after that** — one
    /// step marked with the key, carrying exactly the ways out and outputs the definition names, and
    /// joined to the action's edge so a placement of it can be wired and walked.
    #[test]
    fn a_builtin_action_is_written_from_its_definition_once() {
        with_tx(|tx| {
            let written = action(tx, "test_stamp").expect("write");
            assert_eq!(written.builtin.as_deref(), Some("test_stamp"));
            assert_eq!(written.project_id, None, "the device's library, reached from every project");
            assert_eq!(action(tx, "test_stamp").expect("again").id, written.id, "one per key and version");

            let steps = read::automation_action_steps_of(tx.conn(), written.id).expect("steps");
            let [step]: [AutomationStep; 1] = steps.try_into().expect("one step");
            assert_eq!(step.builtin.as_deref(), Some("test_stamp"));
            assert_eq!(written.entry_step_id, Some(step.id));
            let names = |owner, id| -> Vec<String> {
                read::automation_exits_of(tx.conn(), owner, id)
                    .expect("exits")
                    .into_iter()
                    .map(|e| e.name)
                    .collect()
            };
            let expected =
                vec![DONE_EXIT.to_string(), ERROR_EXIT.to_string(), "stamped".to_string()];
            assert_eq!(names(AutomationOwner::Step, step.id), expected);
            assert_eq!(names(AutomationOwner::Action, written.id), expected);

            // A built-in that leaves by the done way out alone keeps the pair every owner is born with.
            let falls = action(tx, "test_falls").expect("write");
            let falls_step = written_step(tx, falls.id);
            assert_eq!(
                names(AutomationOwner::Step, falls_step.id),
                vec![DONE_EXIT.to_string(), ERROR_EXIT.to_string()],
                "the one it declares is 完了",
            );

            assert!(action(tx, "no_such").is_err(), "a key this build does not carry is refused");
        });
    }

    /// **One action per version** (`AMB-D-1000`): an action written from an older definition is left to
    /// the placements that point at it, a new placement gets the one written from this build's, and the
    /// step a run reads says which of the two it was made from.
    #[test]
    fn a_newer_version_is_written_beside_the_older_and_a_placement_keeps_its_own() {
        with_tx(|tx| {
            let p = picture(tx, "test_stamp");
            let older = p.builtin.action_id;
            assert_eq!(read::automation_action(tx.conn(), older).expect("read").expect("row").builtin_version, Some(1));
            // What a store looks like once this build's definition has moved past the one it was written from.
            tx.conn()
                .execute("UPDATE automation_action SET builtin_version = 0 WHERE id = ?1", [older])
                .expect("an older version");

            let newer = action(tx, "test_stamp").expect("this build's version");
            assert_ne!(newer.id, older, "written beside it, not over it");
            assert_eq!(newer.builtin_version, Some(STAMP.version));
            assert_eq!(action(tx, "test_stamp").expect("again").id, newer.id, "one per version");
            let placed = read::automation_placement(tx.conn(), p.builtin.id).expect("read").expect("row");
            assert_eq!(placed.action_id, older, "the placement keeps the version it was placed with");

            let run = launched(tx, &p.automation);
            assert_eq!(def_of(tx, &run, &p.builtin).builtin_version, Some(0), "the copy says which it was made from");
            assert_eq!(def_of(tx, &run, &p.first).builtin_version, None, "an agent's step has none");
        });
    }

    fn written_step(tx: &WriteTx<'_>, action_id: i64) -> AutomationStep {
        read::automation_action_steps_of(tx.conn(), action_id).expect("steps").remove(0)
    }

    /// **Nothing a built-in declares is edited by hand** — not its action, not its step, not a way out
    /// or an output of either — and nobody is chosen to carry one out.
    #[test]
    fn a_builtin_is_not_edited_and_names_no_agent() {
        with_tx(|tx| {
            let p = picture(tx, "test_stamp");
            let written = action(tx, "test_stamp").expect("found");
            let step = written_step(tx, written.id);
            let refused = |r: Result<()>, what: &str| {
                let e = r.expect_err(what);
                assert!(e.to_string().contains("built into Amenbo"), "{what}: {e}");
            };
            refused(automation::action_update(tx, written.id, Some("mine"), None).map(drop), "rename the action");
            refused(automation::action_delete(tx, written.id), "delete the action");
            refused(
                automation::step_update(tx, step.id, None, Some("do more"), None, None, None, None, None, None, None, None, None, None).map(drop),
                "rewrite the step",
            );
            refused(
                automation::step_update(tx, step.id, None, None, None, None, None, None, None, None, None, None, None, Some(true)).map(drop),
                "put the step in a clean room",
            );
            refused(
                automation::exit_add(tx, AutomationOwner::Step, step.id, Some("another")).map(drop),
                "add a way out to the step",
            );
            let stamped = read::automation_exit_by_name(tx.conn(), AutomationOwner::Step, step.id, Some("stamped"))
                .expect("read")
                .expect("stamped");
            refused(automation::exit_rename(tx, stamped.id, Some("done")).map(drop), "rename its way out");
            refused(automation::step_delete(tx, step.id), "take the step out of the action");
            refused(
                automation::cfg_add(tx, written.id, "more", AutomationCfgKind::Text, false, None).map(drop),
                "declare another setting",
            );

            let chosen = automation::placement_step_set(tx, p.builtin.id, step.id, "claude", None);
            assert!(chosen.is_err(), "nobody is chosen for a built-in");

            // The placement's own answers are the automation's, not the built-in's.
            automation::cfg_set(tx, p.builtin.id, "stamp", Some("\"seen\"")).expect("answer the setting");
        });
    }

    /// **The launch asks no agent of a built-in, and opening it carries it out** — no terminal: it reads
    /// what it was handed and its setting, puts its output down, leaves by the way out the code named,
    /// and the run walks on from there exactly as after an agent's report.
    #[test]
    fn a_builtin_step_is_carried_out_where_it_is_opened() {
        with_tx(|tx| {
            let p = picture(tx, "test_stamp");
            let startable = vec!["claude".to_string()];
            let unmet = check(tx.conn(), p.automation.id, Some(&startable), nothing_asked(), None).expect("check");
            // The picture ends with the task open, and its role starts at a step of its own rather than
            // the built-in that takes a task — each its own reason, and none the one asked here.
            let gaps: Vec<_> = unmet
                .iter()
                .filter(|u| {
                    !matches!(
                        u,
                        Unmet::LeavesTaskOpen { .. } | Unmet::HandsOnTaskTaken { .. } | Unmet::RoleStartTakesNoTask { .. }
                    )
                })
                .collect();
            assert!(gaps.is_empty(), "nobody chosen for the built-in is not a gap: {gaps:?}");

            automation::cfg_set(tx, p.builtin.id, "stamp", Some("\"seen\"")).expect("answer");
            let run = launched(tx, &p.automation);
            let next = past_the_first(tx, &p, &run);
            assert_eq!(next.builtin.as_deref(), Some("test_stamp"));
            assert_eq!(next.agent, "", "its copy names nobody");
            assert_eq!(next.prompt, None, "and carries no prompt");
            // The picture ends after the built-in, and a run does not complete with its task still in
            // progress (`AMB-D-967`), so the task is closed as a step would have closed it.
            let task = read::automation_run_task_last(tx.conn(), run.id)
                .expect("read")
                .and_then(|s| s.task_id)
                .expect("the task the first step took");
            crate::ops::task::set_status(tx, task, crate::model::TaskStatus::Done, crate::model::ActorKind::Ai).expect("close");

            // Only "claude" can be started here, and the built-in is opened all the same.
            let (run_step_id, next) = match open(tx, run.id, next.key(), Some(&startable)).expect("open") {
                Opened::Carried { run_step_id, next } => (run_step_id, next),
                other => panic!("a built-in is carried out, not {other:?}"),
            };
            assert!(matches!(next, Next::Closed(_)), "\"stamped\" closes the run: {next:?}");

            let ran = read::automation_run_step(tx.conn(), run_step_id).expect("read").expect("row");
            assert_eq!(ran.report, "stamped hello");
            let stamped = crate::ops::test_support::way_out(tx, run_step_id, "stamped");
            assert_eq!(ran.exit_id, stamped);
            let outs: Vec<_> = read::automation_run_values_of(tx.conn(), run_step_id)
                .expect("values")
                .into_iter()
                .filter(|v| v.direction == AutomationPortDirection::Out)
                .collect();
            assert_eq!(outs.len(), 1);
            assert_eq!(outs[0].value.as_deref(), Some("hello \"seen\""));
            let run = read::automation_run(tx.conn(), run.id).expect("read").expect("run");
            assert_eq!(run.status, AutomationRunStatus::Completed);
        });
    }

    /// **A built-in that falls over leaves by the error way out**, with what went wrong as its report —
    /// and with no line on it the run halts and calls a person, as it would for an agent's step.
    #[test]
    fn a_builtin_that_falls_over_leaves_by_the_error_way_out() {
        with_tx(|tx| {
            let p = picture(tx, "test_falls");
            let run = launched(tx, &p.automation);
            let next = past_the_first(tx, &p, &run);
            let (run_step_id, next) = match open(tx, run.id, next.key(), None).expect("open") {
                Opened::Carried { run_step_id, next } => (run_step_id, next),
                other => panic!("a built-in is carried out, not {other:?}"),
            };
            assert!(matches!(next, Next::Halted(_)), "the error way out halts: {next:?}");
            let ran = read::automation_run_step(tx.conn(), run_step_id).expect("read").expect("row");
            assert!(ran.report.contains("the floor gave way"), "{}", ran.report);
            assert_eq!(ran.exit_id, crate::ops::test_support::way_out(tx, run_step_id, ERROR_EXIT));
            let run = read::automation_run(tx.conn(), run.id).expect("read").expect("run");
            assert_eq!(run.status, AutomationRunStatus::Failed);
        });
    }

    /// **The screen's table of a built-in's words is this definition's.** The GUI draws
    /// a built-in's words in the screen's language by looking the store's word up among the Japanese
    /// dictionary's `auto.bi.<built-in>.*` entries (`app/src/core/i18n/builtinKeys.ts`). A word renamed
    /// here and not there would be drawn untranslated, and one left there would translate nothing — so
    /// both sides are held to the same set, a built-in at a time.
    #[test]
    fn the_japanese_dictionary_holds_every_word_of_every_builtin() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../app/src/core/i18n/locales/ja.ts");
        let ja = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        for builtin in all().iter().filter(|one| !one.key.starts_with("test_")) {
            // `take_task` is written `takeTask` in the dictionary's keys.
            let section: String = builtin
                .key
                .split('_')
                .enumerate()
                .map(|(nth, part)| match nth {
                    0 => part.to_string(),
                    _ => part[..1].to_uppercase() + &part[1..],
                })
                .collect();
            let head = format!("\"auto.bi.{section}.");
            let written: std::collections::BTreeSet<String> = ja
                .lines()
                .map(str::trim)
                .filter(|line| line.starts_with(&head))
                .map(|line| {
                    let value = line.split_once(": ").expect("a `key: value` line").1.trim_end_matches(',');
                    serde_json::from_str::<String>(value).expect("a quoted value")
                })
                .collect();
            let mut words: std::collections::BTreeSet<String> =
                [builtin.name, builtin.does].into_iter().map(str::to_string).collect();
            words.extend(builtin.steps.iter().chain(builtin.halts).map(|line| line.to_string()));
            for setting in builtin.settings {
                words.insert(setting.name.to_string());
                if let Some(options) = setting.options {
                    words.extend(serde_json::from_str::<Vec<String>>(options).expect("options are a JSON list"));
                }
            }
            words.extend(builtin.ins.iter().map(|port| port.name.to_string()));
            // An earlier version's words stay in the store for the placements still on it.
            if builtin.key == WAIT.key {
                words.insert(crate::ops::automation_builtin_wait::DOES_V1.to_string());
            }
            for exit in builtin.exits {
                words.insert(exit.name.to_string());
                words.extend(exit.outs.iter().map(|port| port.name.to_string()));
            }
            assert_eq!(written, words, "`{}`'s words against the dictionary's `auto.bi.{section}.*`", builtin.key);
        }
    }
}
