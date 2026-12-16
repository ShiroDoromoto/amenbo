//! **The thread that keeps a run going**: it looks at what is running, and opens whatever step is
//! waiting to be opened (`AMB-D-945`).
//!
//! **A run is the subject, not a reaction.** Somebody presses start, or an automation's trigger files a
//! task and starts one, and from there the run carries itself — the same shape as pressing play. The
//! other road available was to hang the advance off the store changing, and that one inverts it: the
//! run would become an answer to somebody else's write, and every entrance into it would carry its own
//! copy of "and then open the next one".
//!
//! **It is not where the truth is.** What a run is doing is in the store, written by the ops that do
//! it; this thread only asks and opens. It dies with the app, and a run that was under way when that
//! happened is swept on the way back up (`AMB-T-5274`) — so nothing is kept here that a restart would
//! have to rebuild. So does the thread a script step's program runs on (`crate::automation`): a run
//! whose script was running is swept the same way, failed as a crash (`AMB-D-961`). One whose thread
//! went while the app stayed up is not left for the sweep: the look finds it and writes it down
//! (`crate::automation::script_left`, `AMB-D-1237`).
//!
//! **What one look costs.** One read of the runs that are running, and one read per run of what it is
//! waiting for — a few more where a step is under way, for which step that is and the task it may have
//! taken — and one per step whose thread is waiting on a program, for whether it is still under way
//! (`tell_steps_that_ended`), so those threads read no store themselves. A look is a handful of small
//! reads on tables with tens of rows in them, through a connection the thread keeps. Whether a step
//! under way is a wait and until when (`AMB-D-983`), or a script step (`AMB-D-1237`), does not change
//! while it stands, so it is read once a step and kept; and whether a run about to open where its round
//! starts has a newer saved version to take up is asked again only where something was committed since
//! (`KeptRuns`, `AMB-D-1282`). The one read that walks tasks — whether a launch has one to take — is
//! used again while nothing has been committed since (`launches_to_top_up`).
//!
//! **No run waits for a task here, and no automation as a whole either** (`AMB-D-1126`). A run whose
//! built-in would wait ends where it comes to it, and its seat is free again; the launch standing fills
//! it once a task of that role turns up (`top_up`, below). Nothing is written while there is none.
//!
//! **And how often.** `WHILE_GOING` while anything is running, because a step is a person-scale
//! thing and a second is under the noticing; `WHILE_IDLE` otherwise, so a machine with no
//! automations on it is not woken five times a second for nothing. A press inside the app skips the
//! wait ([`wake`]); a `start` typed in a terminal cannot reach this process, so that one waits out the
//! idle sleep.
//!
//! **One launch keeps its runs going side by side** (`launches_to_top_up`). Each look asks every running
//! launch whether one of its automation's roles has a free seat under the headcount the launch holds for it,
//! and a task of its own to take, and starts one more run in that seat where it does — so a launch fills
//! its seats one run a look, a run that ends makes room for the next, and a headcount raised on the
//! launch takes hold on the next look. A role none of whose runs is about to take a
//! task is the only one given another, so two runs are not started for one task.
//!
//! **Where an automation is at the most runs that go at once, the one that has waited longest goes
//! first** (`AMB-D-1145`, `top_up_in_turn`). The launches to top up are started in one line, oldest
//! first, each from when the work its run would take came to wait: a task from when it came to be
//! takeable, a pending start from when its trigger wrote it (`AMB-D-1260`).
//!
//! **Triggers are asked here too** (`triggers_to_fire`): each look asks which are due before it looks at
//! the launches. A trigger starts no run itself: it files a task or writes a pending start (`AMB-D-1259`),
//! and the launches asked after it give that a run in the same look, which is opened in the same look
//! too. A trigger keeps the time it is next
//! due in the store and nothing runs beside this thread for it (`AMB-D-983`'s shape): a look sleeps no
//! longer than until the soonest one. The app being closed is what stops them — a terminal starts no
//! run on its own (`AMB-D-995`). A trigger with a script — one that asks whether to file a task, or one
//! that writes what it says — has its programs run on a thread of its own, outside any write, because
//! they may run for hours; the look that finds their answer fires it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, OnceLock, TryLockError};
use std::time::{Duration, Instant};

use amenbo_core::ops::automation_run::{Fired, ScriptsSaid, TopUpDue, TriggerScripts, Unanswered, Waiting};

/// How long between looks while something is running. A step takes minutes, so a second is under
/// what anybody notices — and it is a second rather than half of one because there is no reason to
/// wake a laptop twice as often for a number nobody can see move.
const WHILE_GOING: Duration = Duration::from_secs(1);

/// How long between looks while nothing is. Long enough that an idle machine is left alone, short
/// enough that a run started from a terminal — which cannot reach this process to say so — comes up
/// without anybody wondering whether it worked.
const WHILE_IDLE: Duration = Duration::from_secs(5);

/// How long a trigger or a launch whose run was refused is left before it is asked again
/// (`AMB-D-983`), rather than every look with a warning each time. A run is not held to this: it is
/// still looked at every `WHILE_GOING`.
const WHILE_WAITING: Duration = Duration::from_secs(30);

/// How long a trigger whose scripts have answered is left before they are asked again — the least a
/// trigger waits between two tasks it files. Only an `every` has its `next_at` moved on by a no
/// (`AMB-D-1278`): any other, and one whose program fell over, keeps it, so without this its programs
/// would be started again on every look.
const SCRIPT_ASKED_AGAIN: Duration = Duration::from_secs(60 * amenbo_core::model::MIN_TRIGGER_EVERY_MINUTES as u64);

/// How long the launches to top up are answered from what was found last rather than asked again,
/// while nothing has been committed to the store since ([`KeptTopUps`]). Not for ever, because a task
/// comes to be takeable with nothing written at all — its start date or time arriving (`AMB-D-1082`) —
/// and it is this long at most before a launch is given a run for it.
const TOP_UPS_KEPT: Duration = Duration::from_secs(30);

/// **Where a trigger's scripts stand**, by trigger: running on a thread of their own, or answered and
/// left until they may be asked again.
enum Asking {
    /// These programs of it are running; what they said comes down here when they end — `None` for no.
    Running(TriggerScripts, Receiver<Result<Option<ScriptsSaid>, Unanswered>>),
    /// It answered, and is not asked again until then.
    Answered(Instant),
}

/// What the sleeping thread is woken through. It carries no message: the answer to "is there anything
/// to do" is in the store, and a flag here could only ever be a second, staler copy of it.
static NUDGE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

/// **Look now rather than at the end of the wait.** Called where this process is the one that moved a
/// run — launching it, or opening a step of it — so what the run is waiting for next is picked up at
/// once instead of up to `WHILE_IDLE` later.
///
/// **A `start` typed in a terminal cannot reach here.** The CLI is another process, so a run launched
/// there is found by the next look rather than announced — which is what `WHILE_IDLE` is sized for.
///
/// It is a nudge and not an instruction: what the look finds is still read from the store, so a nudge
/// that arrives when there is nothing to do costs one look.
pub(crate) fn wake() {
    if let Ok(mut nudged) = NUDGE.0.lock() {
        *nudged = true;
        NUDGE.1.notify_all();
    }
}

/// **The read connection the look keeps** (`AMB-D-945`), and the identity of the file it was opened
/// on. A look is a handful of small reads every second, and opening the store for each of them cost
/// more than the reads did, so the thread opens one connection and goes on reading through it. Writes
/// still open their own (`crate::commands::open_store`): the store is in WAL, so a connection that is
/// not inside a read takes nothing from them, and each read here sees what was committed before it.
///
/// **It is dropped and opened again** where a connection kept across looks would read a dead store —
/// the same three cases as the change-detection connection (`crate::commands::store_signature_parts`):
/// a swap about to replace the file ([`release_for_swap`], `AMB-D-704`), the `-shm` it is attached to
/// gone from disk ([`release_orphaned`]), and the file not being the one it was opened on ([`read`]).
/// A read that fails drops it too, so a store mid-swap or mid-migration is not held on to; the next
/// read opens it again.
///
/// In a static rather than on the thread's stack, because a swap asks for it from another thread.
///
/// **`opened` counts the connections opened**, so a `PRAGMA data_version` read through one is never
/// compared with one read through another (`AMB-D-1220`): the two mean nothing side by side.
struct Held {
    store: Option<amenbo_core::Store>,
    path: PathBuf,
    file: (u64, u64),
    opened: u64,
}

static HELD: OnceLock<Mutex<Held>> = OnceLock::new();

fn held() -> std::sync::MutexGuard<'static, Held> {
    let held = HELD.get_or_init(|| {
        // Registered where the connection is born, as the change-detection one is: Windows refuses to
        // replace a file anybody still has open, and core asks before it swaps.
        amenbo_core::swap_lock::release_before_swap(release_for_swap);
        Mutex::new(Held { store: None, path: PathBuf::new(), file: (0, 0), opened: 0 })
    });
    // A read that panicked left nothing half-done here worth refusing over: the connection is opened
    // again where it is in doubt.
    held.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Let go of the look's connection so a `restore` or a migration can replace the store file under it.
/// Reads the static directly rather than through [`held`]: this runs from core, mid-swap, and nothing
/// open yet means nothing to let go of.
fn release_for_swap() {
    let Some(held) = HELD.get() else { return };
    let mut held = held.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    held.store = None;
}

/// **Let go of the look's connection where the `-shm` it is attached to is gone** — called before a
/// write opens the store (`crate::commands::open_store`). An orphaned index is shared with every
/// connection this process opens afterwards, and their writes fail with `disk I/O error` until it is
/// let go of (`crate::commands::store_signature_parts` says why).
///
/// A look reading at that moment is left alone rather than waited for — the write may be its own —
/// and it finds the same thing on its next read.
pub(crate) fn release_orphaned() {
    let Some(held) = HELD.get() else { return };
    let mut held = match held.try_lock() {
        Ok(held) => held,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => return,
    };
    if held.store.is_some() && !crate::commands::shm_file(&held.path).exists() {
        log::warn!("the store's -shm was deleted under the automation watch's connection; reopening it");
        held.store = None;
    }
}

/// **Read the store through the look's connection**, opening it first where there is none, the `-shm`
/// it is attached to is gone, or the store file is not the one it was opened on. The one it had is let
/// go of before the new one is opened, so the new one does not inherit an orphaned index. The migration
/// is asked about on every read, as every open in the app asks (`crate::commands::open_store_read`).
///
/// The lock is held through `f`, so a swap waits for the read to end before it lets go of the
/// connection.
pub(crate) fn read<T>(
    f: impl FnOnce(&amenbo_core::Store) -> Result<T, crate::error::CmdError>,
) -> Result<T, crate::error::CmdError> {
    read_counted(|store, _| f(store))
}

/// [`read`], handing `f` which connection it reads through as well ([`Held`]'s `opened`).
fn read_counted<T>(
    f: impl FnOnce(&amenbo_core::Store, u64) -> Result<T, crate::error::CmdError>,
) -> Result<T, crate::error::CmdError> {
    crate::migrate::gate()?;
    let paths = amenbo_core::config::Paths::resolve()?;
    let mut held = held();
    let file = crate::commands::file_identity(&paths.store_file);
    let alive = crate::commands::shm_file(&paths.store_file).exists()
        && held.file == file
        && held.path == paths.store_file;
    let store = match held.store.take().filter(|_| alive) {
        Some(store) => store,
        None => {
            held.path = paths.store_file.clone();
            held.file = file;
            held.opened = held.opened.wrapping_add(1);
            amenbo_core::Store::open_read_at(paths)?
        }
    };
    let out = f(&store, held.opened);
    if out.is_ok() {
        held.store = Some(store);
    }
    out
}

/// **The steps whose threads are waiting on a program** — a script step's, or a clean-room step's agent
/// (`crate::automation`) — each with the flag its thread reads to know the step is no longer under way.
///
/// A step stops being under way however its run is ended — from the app, or force-cancelled from the
/// CLI, another process — and its program is then stopped with every process it started (`AMB-D-1016`).
/// The look reads whether each of them is still running through the connection it keeps
/// ([`tell_steps_that_ended`]) and raises the flag of each that is not, so the threads open no
/// connection of their own however many of them wait at once (`AMB-D-1282`).
static WAITED_ON: Mutex<Vec<(i64, Arc<AtomicBool>)>> = Mutex::new(Vec::new());

fn waited_on() -> std::sync::MutexGuard<'static, Vec<(i64, Arc<AtomicBool>)>> {
    WAITED_ON.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// **A step a thread is waiting on a program for**, put down for the look to watch ([`WAITED_ON`]) for
/// as long as it is held, and taken off when it is dropped.
pub(crate) struct StepWaitedOn {
    ended: Arc<AtomicBool>,
}

impl StepWaitedOn {
    pub(crate) fn new(run_step: i64) -> Self {
        let ended = Arc::new(AtomicBool::new(false));
        waited_on().push((run_step, ended.clone()));
        StepWaitedOn { ended }
    }

    /// Whether the look has found the step no longer under way. Reads only the flag: no store.
    pub(crate) fn ended(&self) -> bool {
        self.ended.load(Ordering::Relaxed)
    }
}

impl Drop for StepWaitedOn {
    fn drop(&mut self) {
        waited_on().retain(|(_, ended)| !Arc::ptr_eq(ended, &self.ended));
    }
}

/// **Raise the flag of each step waited on that is no longer under way**, read in one go through the
/// look's connection. A step whose row is gone is no longer under way; one that cannot be read is
/// taken as still running, as is every one where the store cannot be read at all — its program then
/// runs on to its end or its timeout.
fn tell_steps_that_ended() {
    let steps: Vec<i64> = waited_on().iter().map(|(run_step, _)| *run_step).collect();
    if steps.is_empty() {
        return;
    }
    let ended = read(|store| {
        let conn = store.read_model().conn();
        Ok(no_longer_running(&steps, |run_step| {
            amenbo_core::store_engine::read::automation_run_step(conn, run_step)
                .map(|step| step.map(|step| step.status))
        }))
    });
    match ended {
        Ok(ended) => tell_ended(&ended),
        Err(e) => {
            log::warn!("the automation watch could not read whether its steps are still under way: {}", e.message_en)
        }
    }
}

/// Of `steps`, the ones `status` says are no longer running: not `running`, or gone. One `status`
/// cannot answer for is left out.
fn no_longer_running<E: std::fmt::Display>(
    steps: &[i64],
    mut status: impl FnMut(i64) -> Result<Option<amenbo_core::model::AutomationRunStepStatus>, E>,
) -> Vec<i64> {
    steps
        .iter()
        .copied()
        .filter(|run_step| match status(*run_step) {
            Ok(Some(status)) => status != amenbo_core::model::AutomationRunStepStatus::Running,
            Ok(None) => true,
            Err(e) => {
                log::warn!("whether step {run_step} is still under way could not be read: {e}");
                false
            }
        })
        .collect()
}

fn tell_ended(ended: &[i64]) {
    for (run_step, flag) in waited_on().iter() {
        if ended.contains(run_step) {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

/// The thread itself. It never returns: the app ending is what ends it.
pub fn watch(app: tauri::AppHandle) {
    // Before the first look, and before anything else in this process can act on a run: what a
    // previous launch left standing is stopped (`sweep`), but for the runs waiting in a wait. Here
    // rather than beside the other startup work because the order matters and this is where it is
    // guaranteed — a look taken first would open a step for a run that is about to be told it crashed.
    sweep();
    // The triggers refused at launch, and when each is asked again. Kept here rather than in the store
    // because it is only a pace: a restart that loses it asks them once more, which is all.
    let mut held = HashMap::new();
    // The triggers whose script is running or has answered. Not cleared by a nudge, so a press in the
    // app does not start a program again; a restart that loses it asks them once more, which is all.
    let mut asking = HashMap::new();
    // The launches whose next run was refused, and when each is asked again. A pace, like `held`.
    let mut refused = HashMap::new();
    // What the last look found of the launches to top up. Thrown away by a nudge too, so a press in the
    // app is answered from the store as it is now.
    let mut top_ups = None;
    // What was read of the runs and is kept from one look to the next. Kept through a nudge: what it
    // holds is either fixed while a step stands or asked again on any commit.
    let mut runs = KeptRuns::default();
    loop {
        tell_steps_that_ended();
        // A failure is not fatal and not a reason to stop looking: the store may be mid-swap, or a
        // run may have been deleted between the two reads. The next look is a second away.
        let pause = match advance(&app, &mut held, &mut asking, &mut refused, &mut top_ups, &mut runs) {
            Ok(pause) => pause,
            Err(e) => {
                log::warn!("the automation watch could not look: {e}");
                WHILE_IDLE
            }
        };
        // A thread waiting on a program is told its step ended no later than a second after: a look
        // that failed does not make it wait out the idle sleep.
        let pause = if waited_on().is_empty() { pause } else { pause.min(WHILE_GOING) };
        if sleep(pause) {
            held.clear();
            refused.clear();
            top_ups = None;
        }
    }
}

/// **Stop what a previous launch left standing**, once, before this one acts on any run.
///
/// A run's steps are terminals and threads of the app, so a `running` row on the way up is a record of
/// what was true before rather than of anything going on now: left alone it holds a task nobody is
/// working. **A run waiting in the built-in that waits is left running**: its wait is read off the
/// store, so it goes on, and the first look ends it where its time has passed meanwhile and draws its
/// card again otherwise (`crate::automation::tell_held`).
///
/// **Nobody is told.** What a person needs to find is the task, and stopping a run hands that back
/// to `todo` with a comment saying how far it got — which is where they work, and it is there
/// whether or not they were looking at a banner when the app came up
/// (`amenbo_core::ops::automation_stop::ended`).
///
/// **The CLI does not do this.** Opening the store from a terminal says nothing about whether the app
/// is running, so a sweep there would stop the runs of an app that is up and watching them.
fn sweep() {
    let swept = crate::commands::open_store()
        .and_then(|mut store| store.automation_sweep().map_err(crate::error::CmdError::from));
    match swept {
        Ok(runs) if !runs.is_empty() => {
            log::info!("{} run(s) left running by the last launch were stopped", runs.len());
        }
        Ok(_) => {}
        // Not fatal and not worth stopping the watch over: what was not swept is swept next launch,
        // and until then it costs the task the run was holding.
        Err(e) => log::warn!("the runs left by the last launch were not swept: {}", e.message_en),
    }
}

/// Wait out one interval, or until somebody nudges — whichever comes first — and answer whether it was
/// a nudge. One that came while the last look was being taken counts too, rather than being lost to
/// a wait that had not started yet.
fn sleep(how_long: Duration) -> bool {
    let Ok(nudged) = NUDGE.0.lock() else { return false };
    let Ok((mut nudged, _)) = NUDGE.1.wait_timeout_while(nudged, how_long, |nudged| !*nudged) else {
        return false;
    };
    std::mem::take(&mut *nudged)
}

/// **One look**: move each running run on as far as it can go, and answer how long to wait before the
/// next one — `WHILE_GOING` while any run is running, and otherwise until the first trigger is due,
/// `WHILE_IDLE` at most.
///
/// A run answers one of three things ([`amenbo_core::ops::automation_run::Waiting`]) and each is acted
/// on here. A step waiting to be opened is opened. A run with a step under way is ended where it is a
/// wait whose time has come, written down where it is a script step nobody waits for any more, and
/// otherwise only checked for a change to the task that step holds since it opened. A run with nowhere
/// left to go is ended — it would otherwise be read again every second for the rest of the session,
/// holding a task nobody is working.
///
/// A run whose step could not be opened is left where it is and looked at again next time. The one
/// that stops a run — a required input with nothing in it — stops it inside the op that found it, so
/// this sees it as a run that is no longer running rather than as a failure to handle.
///
/// Before the runs, new ones are started: the triggers that are due are fired first (`triggers_to_fire`,
/// `fire_in_turn`), so what they file or write is there to take, and then the running launches with a
/// free seat and work waiting (`launches_to_top_up`) are given a run each, longest waiting first
/// (`top_up_in_turn`). The wait is cut short to when the next trigger is due.
fn advance(
    app: &tauri::AppHandle,
    held: &mut HashMap<i64, Instant>,
    asking: &mut HashMap<i64, Asking>,
    refused: &mut HashMap<i64, Instant>,
    top_ups: &mut Option<KeptTopUps>,
    kept: &mut KeptRuns,
) -> Result<Duration, crate::error::CmdError> {
    let (fires, next_trigger) = triggers_to_fire(held, asking)?;
    fire_in_turn(fires, held);
    top_up_in_turn(launches_to_top_up(refused, top_ups)?, refused);
    let running =
        read(|store| Ok(amenbo_core::store_engine::read::automation_run_ids_running(store.read_model().conn())?))?;
    kept.keep_only(&running);
    if let Err(e) = end_what_is_over(app, &running) {
        log::warn!("the terminals of runs that are over could not be ended: {}", e.message_en);
    }
    for run in &running {
        // Asked run by run rather than in one sweep, because opening one writes — and the answer for
        // the run after it is read after that write rather than from a list taken before it.
        let waiting =
            read(|store| Ok(amenbo_core::ops::automation_run::next_def(store.read_model().conn(), *run)?))?;
        match waiting {
            // Before the entry is opened, what has been saved since the version the run points at is
            // taken up (`AMB-D-1015`): a run that came back to its entry starts from the newest saved
            // definition. A run that failed its check has nothing left to open. Whether there is
            // anything to take up is asked again only where something was committed since.
            Waiting::Step(def) => {
                let newer = read_counted(|store, connection| kept.newer_to_take_up(store, connection, *run, &def));
                let def = match newer {
                    Ok(false) => *def,
                    Ok(true) => match crate::automation::take_up_newer(app, *run, *def) {
                        Ok(Some(def)) => def,
                        Ok(None) => continue,
                        Err(e) => {
                            log::warn!("run {run} could not take up a newer saved version: {}", e.message_en);
                            continue;
                        }
                    },
                    Err(e) => {
                        log::warn!("run {run} could not take up a newer saved version: {}", e.message_en);
                        continue;
                    }
                };
                if let Err(e) = crate::automation::automation_step_open(app.clone(), *run, Some(def.key())) {
                    log::warn!("run {run} could not open step {:?}: {}", def.key(), e.message_en)
                }
            }
            // A step under way that the built-in that waits holds open ends here once its time has
            // come (`AMB-D-983`) — this look is the only thing that ends it.
            //
            // A script step whose thread is gone is written down here too (`AMB-D-1237`): from what
            // its thread kept in the run's folder, or by the error way out where nothing was kept.
            //
            // Otherwise the task it holds may have changed since it was opened — deleted out from
            // under it, say — and the pane was told before then (`crate::automation::retell_task`).
            //
            // What the step under way is was read the first time it was seen and kept (`KeptRuns`),
            // so the three are answered without looking its definition up again.
            Waiting::Nothing => {
                let step = match read(|store| kept.under_way(store, *run)) {
                    Ok(step) => step,
                    Err(e) => {
                        log::warn!("run {run} could not read the step it has under way: {}", e.message_en);
                        None
                    }
                };
                if let Some(step) = &step {
                    match crate::automation::time_up(app, *run, step) {
                        Ok(true) => continue,
                        Ok(false) => {}
                        Err(e) => log::warn!("run {run} could not end the wait it holds: {}", e.message_en),
                    }
                    match crate::automation::script_left(app, *run, step) {
                        Ok(true) => continue,
                        Ok(false) => {}
                        Err(e) => log::warn!("run {run} could not write down the script step nobody waits for: {}", e.message_en),
                    }
                }
                // A wait the app was closed on is drawn again on the first look after the start: the
                // run went on waiting, and its pane came back with nothing told to stand on.
                if let Err(e) = read(|store| crate::automation::tell_held(app, store, *run, step.as_ref())) {
                    log::warn!("run {run} could not say which wait it is in: {}", e.message_en);
                }
                if let Err(e) = read(|store| crate::automation::retell_task(app, store, *run)) {
                    log::warn!("run {run} could not say which task its step holds: {}", e.message_en);
                }
            }
            // Ended here rather than by whatever changed the definition: what a run can still do is
            // read off the version the run points at, and an edit that leaves one of a dozen runs with
            // nowhere to go does not know which. A stop hands the task back with a comment saying how
            // far it got, which is where the reader finds it.
            Waiting::NoWayOn => {
                if let Err(e) = give_up(*run) {
                    log::warn!("run {run} has nowhere to go and could not be stopped: {}", e.message_en);
                }
            }
        }
    }
    if !running.is_empty() {
        return Ok(WHILE_GOING);
    }
    let first_due = held.values().min().copied().into_iter().chain(next_trigger).min();
    Ok(first_due
        .map_or(WHILE_IDLE, |due| due.saturating_duration_since(Instant::now()).min(WHILE_IDLE)))
}

/// **One trigger to fire on this look**, with what its scripts said where it has any.
type Fire = (i64, Option<Box<ScriptsSaid>>);

/// **The triggers to fire on this look** ([`amenbo_core::ops::automation_run::triggers_due`]), in the
/// order found, and when the next one not yet due is, if any.
///
/// A trigger whose launch was refused — its automation not saved, its entry not the built-in that files
/// a task, the file its task is read from not there — goes into `held` and is not asked again until
/// `WHILE_WAITING` has passed, rather than every second with a warning each time. Why is kept on the
/// trigger (`AMB-D-1136`), by the store as it answers.
///
/// A trigger due but for its scripts (`ask`) has its programs started on a thread of their own
/// ([`amenbo_core::ops::automation_run::ask_trigger`]), which wakes the look when they end; the look that
/// finds the answer fires it, handing it what they said. Whatever they said, they are not asked again
/// for `SCRIPT_ASKED_AGAIN`, and an `every` that said no not until its interval is up
/// ([`keep_said_no`]). One that said nothing — a program that fell over — is warned about, files
/// nothing, and keeps why on the trigger ([`keep_unanswered`]).
///
/// The triggers whose time came while the triggers are held are kept as such before anything is fired
/// ([`keep_met_while_held`]).
fn triggers_to_fire(
    held: &mut HashMap<i64, Instant>,
    asking: &mut HashMap<i64, Asking>,
) -> Result<(Vec<Fire>, Option<Instant>), crate::error::CmdError> {
    let now = amenbo_core::time::Timestamp::now();
    let found = read(|store| Ok(amenbo_core::ops::automation_run::triggers_due(store.read_model().conn(), now)?))?;
    keep_met_while_held(&found.met_while_held);
    let to_ask = |trigger: &i64| found.ask.iter().any(|(asked, _)| asked == trigger);
    held.retain(|trigger, due| (found.due.contains(trigger) || to_ask(trigger)) && Instant::now() < *due);
    asking.retain(|trigger, standing| match standing {
        Asking::Running(..) => true,
        Asking::Answered(until) => to_ask(trigger) && Instant::now() < *until,
    });
    let mut due: Vec<Fire> =
        found.due.iter().filter(|trigger| !held.contains_key(trigger)).map(|trigger| (*trigger, None)).collect();
    for (trigger, scripts) in &found.ask {
        if !held.contains_key(trigger) && !asking.contains_key(trigger) {
            asking.insert(*trigger, ask(*trigger, scripts.clone()));
        }
    }
    for (trigger, standing) in asking.iter_mut() {
        let Asking::Running(scripts, answer) = standing else { continue };
        let said = match answer.try_recv() {
            Ok(said) => Some(said),
            Err(TryRecvError::Empty) => continue,
            Err(TryRecvError::Disconnected) => None,
        };
        match said {
            Some(Ok(Some(said))) => due.push((*trigger, Some(Box::new(said)))),
            Some(Ok(None)) => keep_said_no(*trigger, scripts),
            Some(Err(unanswered)) => {
                log::warn!("trigger {trigger} had no answer from its script: {}", unanswered.why);
                keep_unanswered(*trigger, &unanswered);
            }
            None => {
                log::warn!("trigger {trigger} lost its script before it answered");
                let lost = Unanswered { why: "it was lost before it answered".to_string(), output_tail: None };
                keep_unanswered(*trigger, &lost);
            }
        }
        *standing = Asking::Answered(Instant::now() + SCRIPT_ASKED_AGAIN);
    }
    let next_at = found.next_at.map(|at| Instant::now() + (at.0 - now.0).to_std().unwrap_or(Duration::ZERO));
    let answered = asking.values().filter_map(|standing| match standing {
        Asking::Answered(until) => Some(*until),
        Asking::Running(..) => None,
    });
    Ok((due, next_at.into_iter().chain(answered).min()))
}

/// **Fire the triggers found on this look**, in the order found (`AMB-D-1259`): each files its task, or
/// writes a pending start of the role it is aimed at, and joins the launch standing or opens one. None
/// starts a run: the launches asked after give what they file or write a run, the longest waiting
/// first ([`top_up_in_turn`]).
///
/// Each is fired in a write of its own, so one refused does not take the others with it, and each asks
/// again there whether it may fire. Nobody pressed anything, so the launch it joins says nothing about
/// who did, cannot see a window, and has asked nobody which agents this machine can start
/// (`AMB-D-792`). The models are asked, as a press in the app asks them. A trigger refused goes into
/// `held`, and is not asked again until `WHILE_WAITING` has passed.
fn fire_in_turn(fires: Vec<Fire>, held: &mut HashMap<i64, Instant>) {
    if fires.is_empty() {
        return;
    }
    let offered = crate::agent_models::offered_here();
    let by = nobody(&offered);
    for (trigger, said) in fires {
        let fired =
            crate::commands::with_store_mut(|store| Ok(store.automation_trigger_fire(trigger, &by, said.as_deref())?));
        match fired {
            Ok(Some(Fired::Task { task_id })) => log::info!("trigger {trigger} filed task {task_id}"),
            Ok(Some(Fired::PendingStart(pending))) => {
                log::info!("trigger {trigger} wrote pending start {}", pending.id)
            }
            Ok(None) => {}
            Err(e) => {
                log::warn!("trigger {trigger} could not fire: {}", e.message_en);
                held.insert(trigger, Instant::now() + WHILE_WAITING);
            }
        }
    }
}

/// **Give the launches found on this look one more run each, longest waiting first** (`AMB-D-1145`,
/// `AMB-D-1260`) — each from since when the work its run would take has waited, so where an automation
/// is at the most runs that go at once the work that has waited longest goes first. Two that have
/// waited as long go in the order found.
///
/// Each is started in a write of its own, so one refused does not take the others with it, and each asks
/// again there whether it may start: one that the runs started before it on this look left no room for
/// starts nothing, and waits for the next. A run topped up is started by whoever opened its launch: no
/// step is judged on its agent, and the run waits for its first step to be opened as one started from a
/// terminal does. A launch whose run was refused goes into `refused`, and is not asked again until
/// `WHILE_WAITING` has passed.
fn top_up_in_turn(mut due: Vec<TopUpDue>, refused: &mut HashMap<i64, Instant>) {
    if due.is_empty() {
        return;
    }
    due.sort_by_key(|due| due.since);
    let offered = crate::agent_models::offered_here();
    let by = nobody(&offered);
    for TopUpDue { launch_id: launch, .. } in due {
        match crate::commands::with_store_mut(|store| Ok(store.automation_launch_top_up(launch, &by)?)) {
            Ok(Some(run)) => log::info!("launch {launch} had room and work waiting, and started run {}", run.id),
            Ok(None) => {}
            Err(e) => {
                log::warn!("launch {launch} could not start another run: {}", e.message_en);
                refused.insert(launch, Instant::now() + WHILE_WAITING);
            }
        }
    }
}

/// **Who fires a trigger or tops up a launch on a look**: nobody pressed anything, so it says nothing
/// about who did, cannot see a window, and has asked nobody which agents this machine can start
/// (`AMB-D-792`). The models are asked, as a press in the app asks them.
fn nobody(offered: &amenbo_core::ops::automation_run::ModelsHere) -> amenbo_core::ops::automation_run::Launcher<'_> {
    amenbo_core::ops::automation_run::Launcher {
        default_agent: None,
        startable: None,
        models: offered,
        workspace_open: None,
        by: None,
    }
}

/// **Keep on the triggers whose time came while the triggers are held that it did** (`AMB-D-1275`,
/// [`amenbo_core::ops::automation_run::TriggersDue::met_while_held`]), so the hold can say how many start
/// once it ends. Only the ones not yet kept under the hold in force are found, so a look under a hold
/// writes nothing once it has kept them. Warned about and left for the next look where it cannot be
/// written.
fn keep_met_while_held(triggers: &[i64]) {
    if triggers.is_empty() {
        return;
    }
    let kept = crate::commands::with_store_mut(|store| Ok(store.automation_triggers_met_while_held(triggers)?));
    if let Err(e) = kept {
        log::warn!("triggers {triggers:?} could not keep that their time came while held: {}", e.message_en);
    }
}

/// **Keep on a trigger that its programs gave no answer, why, and the end of what they printed**
/// (`AMB-D-1136`, [`amenbo_core::ops::automation_run::unanswered`]). A store that cannot take it is warned about.
fn keep_unanswered(trigger: i64, unanswered: &Unanswered) {
    let why = amenbo_core::ops::automation_run::unanswered(unanswered);
    let kept = crate::commands::with_store_mut(|store| Ok(store.automation_trigger_refused(trigger, &why)?));
    if let Err(e) = kept {
        log::warn!("trigger {trigger} could not keep why it started nothing: {}", e.message_en);
    }
}

/// **Keep what a trigger comes to, the `scripts` run for it having said no** (`AMB-D-1278`,
/// [`amenbo_core::ops::automation_run::said_no`]). A store that cannot take it is warned about, and the
/// trigger is asked again after `SCRIPT_ASKED_AGAIN`.
fn keep_said_no(trigger: i64, scripts: &TriggerScripts) {
    let kept = crate::commands::with_store_mut(|store| Ok(store.automation_trigger_said_no(trigger, scripts)?));
    if let Err(e) = kept {
        log::warn!("trigger {trigger} could not keep that its script said no: {}", e.message_en);
    }
}

/// **Start a trigger's scripts** on a thread of their own, and wake the look once they have answered.
/// Each is stopped only at its timeout: nothing in the app waits on them.
fn ask(trigger: i64, scripts: TriggerScripts) -> Asking {
    let (tell, answer) = std::sync::mpsc::channel();
    let run = scripts.clone();
    let started = std::thread::Builder::new().name(format!("trigger-script-{trigger}")).spawn(move || {
        let said = amenbo_core::ops::automation_run::ask_trigger(&run, || false);
        let _ = tell.send(said);
        wake();
    });
    if let Err(e) = started {
        log::warn!("trigger {trigger} could not start a thread for its script: {e}");
    }
    Asking::Running(scripts, answer)
}

/// **The running launches to give one more run on this look, where a role has a free seat and work to
/// take** — a task, or a pending start for a role started by a trigger
/// ([`amenbo_core::ops::automation_run::top_ups_due`]) — each with since when that work has waited.
///
/// Looked at every look, as the runs are. A launch stays running with no run going until a person stops
/// it, and what is asked of it — for each role with a free seat, the tasks it would take read oldest
/// made first until none can have waited longer — is the dearest read a look makes. So **it is asked
/// again only where the answer may have moved** ([`KeptTopUps`]): something committed to the store
/// since, a launch running or refused that was not, or `TOP_UPS_KEPT` gone by. Otherwise the last
/// answer is used again as it was, its `since` with it (`AMB-D-1145`).
///
/// A launch whose run was refused is in `refused` and is not asked again until `WHILE_WAITING` has
/// passed, rather than every second with a warning each time.
fn launches_to_top_up(
    refused: &mut HashMap<i64, Instant>,
    kept: &mut Option<KeptTopUps>,
) -> Result<Vec<TopUpDue>, crate::error::CmdError> {
    let now = Instant::now();
    refused.retain(|_, due| now < *due);
    let due = read_counted(|store, connection| {
        let conn = store.read_model().conn();
        // Read before the launches: a commit landing between the two leaves an answer kept under the
        // older number, which the next look then finds moved and asks again.
        let data_version = amenbo_core::store_engine::read::data_version(conn)?;
        let launches: Vec<i64> = amenbo_core::store_engine::read::automation_launches_running(conn)?
            .into_iter()
            .map(|launch| launch.id)
            .filter(|launch| !refused.contains_key(launch))
            .collect();
        let asked = TopUpsAsked { connection, data_version, launches };
        if let Some(due) = still_kept(kept.as_ref(), &asked, now) {
            return Ok(due.to_vec());
        }
        let due = amenbo_core::ops::automation_run::top_ups_due(conn, &asked.launches)?;
        *kept = Some(KeptTopUps { asked, until: now + TOP_UPS_KEPT, due: due.clone() });
        Ok(due)
    })?;
    Ok(due)
}

/// **What the launches to top up were asked under**: through which connection, at which
/// `PRAGMA data_version` read through it, and for which launches.
///
/// `data_version` moves on any other connection's commit and never on this one's (`AMB-D-1220`), and
/// this one only reads — so a top-up this thread starts, written through a connection of its own, moves
/// it as a write from a terminal does.
#[derive(Clone, Debug, PartialEq, Eq)]
struct TopUpsAsked {
    connection: u64,
    data_version: i64,
    launches: Vec<i64>,
}

/// **What the looks keep of the running runs from one to the next** (`AMB-D-1282`), so a run that only
/// waits on its step under way costs a look no definition looked up and no store opened, however many
/// runs there are, and a run standing before a step is not asked again on every look whether it has a
/// newer saved version to take up.
///
/// - **What a step under way is** ([`crate::automation::UnderWay`]), by run: read the first time a look
///   finds the step and kept while the same step stands, because none of it changes while it does
///   ([`amenbo_core::ops::automation_builtin::standing`]). A run whose step changed is read again.
/// - **That a run about to open a step had nothing newer to take up** ([`EntryAsked`]), by run: used
///   again only where it was asked through the same connection, at the same `PRAGMA data_version`, for
///   the same step. A version saved since is a commit, so it is taken up on the next look
///   (`AMB-D-1236`), never kept out by an old answer.
///
/// A run that is no longer running is let go of ([`KeptRuns::keep_only`]).
#[derive(Default)]
struct KeptRuns {
    steps: HashMap<i64, crate::automation::UnderWay>,
    no_newer: HashMap<i64, EntryAsked>,
}

/// **What a run about to open a step was asked under**, where it had nothing newer to take up: through
/// which connection, at which `PRAGMA data_version` read through it (`AMB-D-1220`), and before which step.
#[derive(Clone, Debug, PartialEq, Eq)]
struct EntryAsked {
    connection: u64,
    data_version: i64,
    def: amenbo_core::model::RunDefKey,
}

impl KeptRuns {
    /// Let go of what is kept of runs not in `running`.
    fn keep_only(&mut self, running: &[i64]) {
        self.steps.retain(|run, _| running.contains(run));
        self.no_newer.retain(|run, _| running.contains(run));
    }

    /// **The step `run` has under way, and what it is** — read off the store each look, which costs two
    /// small reads, and looked up ([`amenbo_core::ops::automation_builtin::standing`]) only where it is
    /// not the step kept for the run. `None` where nothing is under way.
    fn under_way(
        &mut self,
        store: &amenbo_core::Store,
        run: i64,
    ) -> Result<Option<crate::automation::UnderWay>, crate::error::CmdError> {
        let conn = store.read_model().conn();
        let Some(step) = amenbo_core::ops::automation_builtin::under_way(conn, run)? else {
            self.steps.remove(&run);
            return Ok(None);
        };
        if let Some(kept) = self.steps.get(&run).filter(|kept| kept.run_step == step.id) {
            return Ok(Some(*kept));
        }
        let standing = amenbo_core::ops::automation_builtin::standing(conn, &step)?;
        let kept = crate::automation::UnderWay { run_step: step.id, started_at: step.started_at, standing };
        self.steps.insert(run, kept);
        Ok(Some(kept))
    }

    /// **Whether `run` has a newer saved version to take up before it opens `def`**
    /// ([`crate::automation::newer_to_take_up`]) — answered no from what was kept where nothing has been
    /// committed since it was last asked, read through `connection` ([`Held`]'s `opened`).
    fn newer_to_take_up(
        &mut self,
        store: &amenbo_core::Store,
        connection: u64,
        run: i64,
        def: &amenbo_core::model::AutomationRunDef,
    ) -> Result<bool, crate::error::CmdError> {
        // Read before the run: a commit landing between the two leaves an answer kept under the older
        // number, which the next look then finds moved and asks again.
        let data_version = amenbo_core::store_engine::read::data_version(store.read_model().conn())?;
        let asked = EntryAsked { connection, data_version, def: def.key() };
        if self.no_newer.get(&run) == Some(&asked) {
            return Ok(false);
        }
        let newer = crate::automation::newer_to_take_up(store, run, def)?;
        match newer {
            true => self.no_newer.remove(&run),
            false => self.no_newer.insert(run, asked),
        };
        Ok(newer)
    }
}

/// **The launches to top up as the last look found them** ([`launches_to_top_up`]), kept until
/// `until`, an empty answer the same as any — a launch with no task to take is what most looks find.
struct KeptTopUps {
    asked: TopUpsAsked,
    until: Instant,
    due: Vec<amenbo_core::ops::automation_run::TopUpDue>,
}

/// **The kept answer, where it was asked under the same as now and is not out of date** — `None` where
/// it must be asked again.
fn still_kept<'a>(
    kept: Option<&'a KeptTopUps>,
    asked: &TopUpsAsked,
    now: Instant,
) -> Option<&'a [amenbo_core::ops::automation_run::TopUpDue]> {
    kept.filter(|kept| kept.asked == *asked && now < kept.until).map(|kept| kept.due.as_slice())
}

/// **End the terminal of a run that is over** — completed, failed or canceled — and forget what was
/// kept of its step for a face coming up ([`crate::automation::StepsStanding`]).
///
/// A step's terminal is otherwise ended only as the next step opens ([`crate::pty::end_steps_of`]), so
/// the last one of a run would stand there after it: the agent waiting for input, still typing
/// commands, over a task the run has handed back. A run ends by many roads, one of
/// them a `step-done` typed in another process, and this look is the one place all of them pass. A
/// built-in or a script step a run stopped on was kept the same way, and without this a workspace put
/// up again stood the stopped run's pane once more.
///
/// **The screen of an agent's step that failed the run is kept before its terminal is ended**
/// (`crate::automation::keep_failed_screen`), so the round can be read from the task it was filed as
/// once the terminal is gone.
///
/// A paused run keeps its terminal and what was kept of it: it is not over, and the step it paused
/// after may be asked why. A script step's terminal whose program has ended is not one this looks at:
/// there is nothing in it to stop, and it stays for its pane to read (`crate::pty::runs_with_steps`).
/// The store is read only where a terminal or a kept step stands for a run that is not running, which
/// is none on most looks.
fn end_what_is_over(app: &tauri::AppHandle, running: &[i64]) -> Result<(), crate::error::CmdError> {
    let terminals: Vec<i64> =
        crate::pty::runs_with_steps(app).into_iter().filter(|run| !running.contains(run)).collect();
    let kept: Vec<i64> = crate::automation::runs_standing(app)
        .into_iter()
        .filter(|run| !running.contains(run))
        .collect();
    if terminals.is_empty() && kept.is_empty() {
        return Ok(());
    }
    let live = read(|store| {
        let conn = store.read_model().conn();
        crate::automation::runs_still_standing(terminals.iter().chain(kept.iter()).copied(), |run| {
            Ok(amenbo_core::store_engine::read::automation_run(conn, run)?.map(|it| it.status))
        })
    })?;
    for run in terminals.into_iter().filter(|run| !live.contains(run)) {
        // An agent's step that failed the run by its own error way out is still on its terminal, and
        // the screen it stood at is kept before the terminal goes (`crate::automation::keep_failed_screen`).
        for (run_step, screen) in crate::pty::step_screens_of(app, run) {
            crate::automation::keep_failed_screen(run_step, &screen, None);
        }
        crate::pty::end_steps_of(app, run);
    }
    for run in kept.into_iter().filter(|run| !live.contains(run)) {
        crate::automation::forget_standing(app, run);
    }
    Ok(())
}

/// **End a run that cannot go on**, with the reason that says so
/// ([`amenbo_core::model::AutomationStoppedReason::NoWayOn`]).
fn give_up(run: i64) -> Result<(), crate::error::CmdError> {
    let mut store = crate::commands::open_store()?;
    let ended =
        store.automation_stop(
            run,
            amenbo_core::ops::automation_stop::Ending::Failed(
                amenbo_core::model::AutomationStoppedReason::NoWayOn,
            ),
        )?;
    log::info!("run {} had nowhere left to go and was stopped", ended.run.id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_not_running_or_gone_is_no_longer_running_and_one_unread_is_left_running() {
        use amenbo_core::model::AutomationRunStepStatus;
        let ended = no_longer_running(&[1, 2, 3, 4], |run_step| match run_step {
            1 => Ok(Some(AutomationRunStepStatus::Running)),
            2 => Ok(Some(AutomationRunStepStatus::Done)),
            3 => Ok(None),
            _ => Err("busy"),
        });
        assert_eq!(ended, vec![2, 3]);
    }

    #[test]
    fn a_step_told_it_ended_reads_so_and_is_taken_off_when_dropped() {
        // Ids no other test puts down, since the list is shared by the whole process.
        let told = StepWaitedOn::new(-9101);
        let other = StepWaitedOn::new(-9102);
        assert!(!told.ended());
        tell_ended(&[-9101]);
        assert!(told.ended());
        assert!(!other.ended());
        drop(told);
        drop(other);
        assert!(!waited_on().iter().any(|(run_step, _)| [-9101, -9102].contains(run_step)));
    }

    fn asked(connection: u64, data_version: i64, launches: &[i64]) -> TopUpsAsked {
        TopUpsAsked { connection, data_version, launches: launches.to_vec() }
    }

    fn kept(asked: TopUpsAsked, until: Instant, due: Vec<TopUpDue>) -> KeptTopUps {
        KeptTopUps { asked, until, due }
    }

    #[test]
    fn the_same_ask_inside_its_time_is_answered_from_what_was_kept() {
        let now = Instant::now();
        let due = vec![TopUpDue { launch_id: 7, since: amenbo_core::time::Timestamp::now() }];
        let k = kept(asked(1, 5, &[7, 8]), now + TOP_UPS_KEPT, due.clone());
        assert_eq!(still_kept(Some(&k), &asked(1, 5, &[7, 8]), now), Some(due.as_slice()));
    }

    #[test]
    fn an_empty_answer_is_kept_like_any() {
        let now = Instant::now();
        let k = kept(asked(1, 5, &[7]), now + TOP_UPS_KEPT, Vec::new());
        assert_eq!(still_kept(Some(&k), &asked(1, 5, &[7]), now), Some(&[][..]));
    }

    #[test]
    fn a_commit_since_asks_again() {
        let now = Instant::now();
        let k = kept(asked(1, 5, &[7]), now + TOP_UPS_KEPT, Vec::new());
        assert_eq!(still_kept(Some(&k), &asked(1, 6, &[7]), now), None);
    }

    #[test]
    fn another_connection_asks_again_even_at_the_same_number() {
        let now = Instant::now();
        let k = kept(asked(1, 5, &[7]), now + TOP_UPS_KEPT, Vec::new());
        assert_eq!(still_kept(Some(&k), &asked(2, 5, &[7]), now), None);
    }

    #[test]
    fn other_launches_ask_again() {
        let now = Instant::now();
        let k = kept(asked(1, 5, &[7, 8]), now + TOP_UPS_KEPT, Vec::new());
        assert_eq!(still_kept(Some(&k), &asked(1, 5, &[7]), now), None);
    }

    #[test]
    fn an_answer_out_of_date_asks_again_with_nothing_committed() {
        let now = Instant::now();
        let k = kept(asked(1, 5, &[7]), now + TOP_UPS_KEPT, Vec::new());
        assert_eq!(still_kept(Some(&k), &asked(1, 5, &[7]), now + TOP_UPS_KEPT), None);
    }

    #[test]
    fn nothing_kept_asks() {
        assert_eq!(still_kept(None, &asked(1, 5, &[7]), Instant::now()), None);
    }

    /// A store with run 911 running and its step 9110 under way, started now. The version it ran is not
    /// saved here, so the step is read as neither a wait nor a script — which is still a look up.
    fn seed_a_run_with_a_step_under_way(name: &str) {
        let tmp = amenbo_scratch::scratch(name);
        std::env::set_var("AMENBO_HOME", &tmp);
        drop(amenbo_core::Store::open().unwrap());
        let paths = amenbo_core::config::Paths::resolve().unwrap();
        let conn = rusqlite::Connection::open(&paths.store_file).unwrap();
        let now = amenbo_core::time::Timestamp::now().to_rfc3339_z();
        conn.execute_batch(&format!(
            "BEGIN;
             INSERT INTO project (id, name, default_view) VALUES (911, 'Alice', 'list');
             INSERT INTO automation (id, project_id, name) VALUES (911, 911, 'Build');
             INSERT INTO automation_run (id, automation_id, project_id, status, started_at, automation_version)
                 VALUES (911, 911, 911, 'running', '{now}', 3);
             INSERT INTO automation_run_step
                 (id, run_id, seq, status, started_at, automation_version, placement_id, step_id)
                 VALUES (9110, 911, 1, 'running', '{now}', 3, 77, 5);
             UPDATE project SET created_at = '{now}', updated_at = '{now}';
             UPDATE automation SET created_at = '{now}', updated_at = '{now}';
             UPDATE automation_run SET created_at = started_at, updated_at = started_at;
             UPDATE automation_run_step SET created_at = started_at, updated_at = started_at;
             COMMIT;"
        ))
        .unwrap();
    }

    /// **A run that only waits on its step under way costs the looks after the first no definition looked
    /// up and no store opened** (`AMB-D-1282`): what the step is was read once, on the first look, and
    /// every look after reads only which step stands, through the connection the thread keeps.
    #[test]
    fn a_step_under_way_is_looked_up_once_and_kept() {
        let _env = crate::commands::tests::env_guard();
        seed_a_run_with_a_step_under_way("automation-watch-step-kept");
        let mut kept = KeptRuns::default();

        let defs = amenbo_core::perf::def_lookups();
        let first = read(|store| kept.under_way(store, 911)).unwrap().expect("a step under way");
        assert_eq!(first.run_step, 9110);
        assert_eq!(amenbo_core::perf::def_lookups() - defs, 1, "the first look looks the step up");
        assert_eq!(first.standing, amenbo_core::ops::automation_builtin::Standing { held_until: None, script: false });

        let (opens, defs, connection) = (amenbo_core::perf::store_opens(), amenbo_core::perf::def_lookups(), held().opened);
        for _ in 0..3 {
            assert_eq!(read(|store| kept.under_way(store, 911)).unwrap(), Some(first));
        }
        assert_eq!(amenbo_core::perf::def_lookups(), defs, "no look after the first looks the step up");
        assert_eq!(amenbo_core::perf::store_opens(), opens, "no look after the first opens a store");
        assert_eq!(held().opened, connection, "the looks read through the one connection kept");

        kept.keep_only(&[]);
        let defs = amenbo_core::perf::def_lookups();
        read(|store| kept.under_way(store, 911)).unwrap();
        assert_eq!(amenbo_core::perf::def_lookups() - defs, 1, "a run let go of is looked up again");
    }

    /// **A run about to open a step is asked again whether it has a newer saved version only where
    /// something was committed since** (`AMB-D-1236`): the same connection at the same `data_version`
    /// is answered from what was kept, and a commit from elsewhere asks again.
    #[test]
    fn a_run_before_a_step_is_asked_again_only_after_a_commit() {
        let _env = crate::commands::tests::env_guard();
        seed_a_run_with_a_step_under_way("automation-watch-entry-kept");
        let mut kept = KeptRuns::default();
        let def = amenbo_core::model::AutomationRunDef::default();

        assert!(!read_counted(|store, connection| kept.newer_to_take_up(store, connection, 911, &def)).unwrap());
        let first = kept.no_newer.get(&911).cloned().expect("no newer is kept");
        let opens = amenbo_core::perf::store_opens();
        assert!(!read_counted(|store, connection| kept.newer_to_take_up(store, connection, 911, &def)).unwrap());
        assert_eq!(kept.no_newer.get(&911), Some(&first));
        assert_eq!(amenbo_core::perf::store_opens(), opens, "asked again through the connection kept");

        let paths = amenbo_core::config::Paths::resolve().unwrap();
        let conn = rusqlite::Connection::open(&paths.store_file).unwrap();
        conn.execute_batch("UPDATE automation SET name = 'Build again' WHERE id = 911;").unwrap();
        assert!(!read_counted(|store, connection| kept.newer_to_take_up(store, connection, 911, &def)).unwrap());
        let again = kept.no_newer.get(&911).cloned().expect("no newer is kept");
        assert_eq!(again.connection, first.connection);
        assert_ne!(again.data_version, first.data_version, "the commit was seen and the run asked again");
    }

    /// **Runs the look passes by without acting on**, `n` of each kind, in a store of their own: runs held
    /// in the built-in that waits, with a long time left; runs whose script step a thread still waits
    /// for; and runs about to open a step, with nothing newer saved to take up.
    struct Passed {
        held: Vec<i64>,
        script: Vec<i64>,
        before: Vec<i64>,
    }

    /// The step under way of a run [`seed_runs`] put down.
    fn step_of(run: i64) -> i64 {
        run * 10
    }

    /// **A store of `n` runs of each kind** ([`Passed`]), written as rows. The version the runs point at
    /// is not saved here, so a step under way reads as neither a wait nor a script: what the watch keeps
    /// of each is set after the first look ([`looks_at`]). A script step started a minute ago, so it is
    /// old enough to be asked whether anybody waits for it.
    fn seed_runs(n: usize) -> Passed {
        let tmp = amenbo_scratch::scratch("automation-watch-scaling");
        std::env::set_var("AMENBO_HOME", &tmp);
        drop(amenbo_core::Store::open().unwrap());
        let n = i64::try_from(n).unwrap();
        let passed = Passed {
            held: (0..n).map(|i| 92_000 + i).collect(),
            script: (0..n).map(|i| 93_000 + i).collect(),
            before: (0..n).map(|i| 94_000 + i).collect(),
        };
        let now = amenbo_core::time::Timestamp::now();
        let ago = amenbo_core::time::Timestamp(now.0 - chrono::Duration::minutes(1));
        let mut sql = String::from(
            "BEGIN;
             INSERT INTO project (id, name, default_view) VALUES (92, 'Alice', 'list');
             INSERT INTO automation (id, project_id, name) VALUES (92, 92, 'Build');",
        );
        for &run in passed.held.iter().chain(&passed.script).chain(&passed.before) {
            sql += &format!(
                "INSERT INTO automation_run (id, automation_id, project_id, status, started_at, automation_version)
                     VALUES ({run}, 92, 92, 'running', '{}', 3);",
                now.to_rfc3339_z()
            );
        }
        for (runs, at) in [(&passed.held, now), (&passed.script, ago)] {
            for &run in runs {
                sql += &format!(
                    "INSERT INTO automation_run_step
                         (id, run_id, seq, status, started_at, automation_version, placement_id, step_id)
                         VALUES ({}, {run}, 1, 'running', '{}', 3, 77, 5);",
                    step_of(run),
                    at.to_rfc3339_z()
                );
            }
        }
        let now = now.to_rfc3339_z();
        sql += &format!(
            "UPDATE project SET created_at = '{now}', updated_at = '{now}';
             UPDATE automation SET created_at = '{now}', updated_at = '{now}';
             UPDATE automation_run SET created_at = started_at, updated_at = started_at;
             UPDATE automation_run_step SET created_at = started_at, updated_at = started_at;
             COMMIT;"
        );
        let paths = amenbo_core::config::Paths::resolve().unwrap();
        rusqlite::Connection::open(&paths.store_file).unwrap().execute_batch(&sql).unwrap();
        passed
    }

    /// **One look at the runs**, as [`advance`] takes it at each, up to where it would act: a run with
    /// a step under way is asked whether its wait is over ([`crate::automation::time_has_come`], as
    /// [`crate::automation::time_up`] asks it) and whether its script step has nobody waiting for it
    /// ([`crate::automation::nobody_waits_for`], as [`crate::automation::script_left`] asks it); a run
    /// about to open a step, whether it has a newer saved version to take up first
    /// ([`KeptRuns::newer_to_take_up`], before [`crate::automation::take_up_newer`]). Every one answers
    /// no, so nothing here needs the app's handle.
    fn look(kept: &mut KeptRuns, passed: &Passed) {
        for &run in passed.held.iter().chain(&passed.script) {
            let step = read(|store| kept.under_way(store, run)).unwrap().expect("a step under way");
            assert!(!crate::automation::time_has_come(&step), "run {run}: no wait is over");
            assert_eq!(crate::automation::nobody_waits_for(run, &step).unwrap(), None, "run {run}: nothing is left");
        }
        let def = amenbo_core::model::AutomationRunDef::default();
        for &run in &passed.before {
            let newer = read_counted(|store, connection| kept.newer_to_take_up(store, connection, run, &def)).unwrap();
            assert!(!newer, "run {run}: nothing newer is saved");
        }
    }

    /// **What one look cost**, counted on this thread and on the connection the look reads through.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct LookCost {
        /// The statements run through the look's connection — a trigger's own are part of the one that
        /// fired it.
        statements: usize,
        /// Stores opened.
        store_opens: u64,
        /// Connections the look opened in place of the one it keeps ([`Held`]'s `opened`).
        reconnects: u64,
        /// Step definitions looked up.
        def_lookups: u64,
    }

    /// Count the statements run through the look's connection from here on.
    fn traced() -> Arc<std::sync::atomic::AtomicUsize> {
        use rusqlite::trace::{TraceEvent, TraceEventCodes};
        let statements = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = statements.clone();
        let mut held = held();
        let store = held.store.as_mut().expect("the look's connection is open");
        store
            .read_model_mut()
            .conn_mut()
            .trace_v2(
                TraceEventCodes::SQLITE_TRACE_STMT,
                Some(move |event: TraceEvent<'_>| {
                    let TraceEvent::Stmt(_, sql) = event else { return };
                    // A trigger's statements are announced as a comment naming it.
                    if !sql.starts_with("--") {
                        counted.fetch_add(1, Ordering::Relaxed);
                    }
                }),
            )
            .unwrap();
        statements
    }

    /// Stop counting on the look's connection.
    fn untraced() {
        let mut held = held();
        if let Some(store) = held.store.as_mut() {
            let none: Option<fn(rusqlite::trace::TraceEvent<'_>)> = None;
            store.read_model_mut().conn_mut().trace_v2(rusqlite::trace::TraceEventCodes::empty(), none).unwrap();
        }
    }

    /// **Two looks at a store of `n` runs of each kind**, after the first that reads what each step is,
    /// with nothing written between them.
    fn looks_at(n: usize) -> [LookCost; 2] {
        let passed = seed_runs(n);
        let waited: Vec<crate::automation::WaitedFor> =
            passed.script.iter().map(|run| crate::automation::WaitedFor::start(step_of(*run))).collect();
        let mut kept = KeptRuns::default();
        look(&mut kept, &passed);
        // What the first look kept is what a saved version's wait and script step would have it be.
        let until = amenbo_core::time::Timestamp(amenbo_core::time::Timestamp::now().0 + chrono::Duration::hours(1));
        for (runs, standing) in [
            (&passed.held, amenbo_core::ops::automation_builtin::Standing { held_until: Some(until), script: false }),
            (&passed.script, amenbo_core::ops::automation_builtin::Standing { held_until: None, script: true }),
        ] {
            for run in runs {
                kept.steps.get_mut(run).expect("the step is kept").standing = standing;
            }
        }

        let statements = traced();
        let cost = |kept: &mut KeptRuns| {
            let before = (
                statements.load(Ordering::Relaxed),
                amenbo_core::perf::store_opens(),
                held().opened,
                amenbo_core::perf::def_lookups(),
            );
            look(kept, &passed);
            LookCost {
                statements: statements.load(Ordering::Relaxed) - before.0,
                store_opens: amenbo_core::perf::store_opens() - before.1,
                reconnects: held().opened - before.2,
                def_lookups: amenbo_core::perf::def_lookups() - before.3,
            }
        };
        let costs = [cost(&mut kept), cost(&mut kept)];
        untraced();
        drop(waited);
        costs
    }

    /// **A look costs each run the same, however many runs there are** (`AMB-D-1282`): with 1, 10 and 30
    /// runs of each kind, a look that finds every wait still running, every script step still waited
    /// for and nothing newer saved runs as many statements for each run, opens no store and no
    /// connection in place of the one it keeps, and looks no definition up — nothing was written since
    /// the look before.
    #[test]
    fn a_look_costs_each_run_the_same_however_many_runs_there_are() {
        let _env = crate::commands::tests::env_guard();
        let all = [1, 10, 30].map(|n| (3 * n, looks_at(n)));

        for (runs, looks) in &all {
            assert_eq!(looks[0], looks[1], "{runs} runs: two looks with nothing written between are alike");
            let look = looks[0];
            assert!(look.statements >= *runs, "{runs} runs: each run is read through the look's connection: {look:?}");
            assert_eq!(look.store_opens, 0, "{runs} runs: nothing was written, so no store is opened");
            assert_eq!(look.reconnects, 0, "{runs} runs: the look reads through the connection it keeps");
            assert_eq!(look.def_lookups, 0, "{runs} runs: nothing was written, so no definition is looked up");
        }
        for pair in all.windows(2) {
            let ((fewer, a), (more, b)) = (pair[0], pair[1]);
            assert_eq!(
                a[0].statements * more,
                b[0].statements * fewer,
                "a look costs a run alike with {fewer} runs and {more}: {:?} {:?}",
                a[0],
                b[0]
            );
        }
    }
}
